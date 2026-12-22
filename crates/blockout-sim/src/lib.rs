//! Player movement for play mode, and a headless player for the `play`
//! command. Movement uses Rapier's character controller (Rapier is a Rust
//! physics library): it climbs steps, walks slopes up to the player's limit
//! and stays on the ground. Every shape of the level is a fixed collider.
//!
//! Positions in this crate's API are the player's feet. Facing (`yaw`) is
//! in radians, 0 toward north (-Z), growing clockwise seen from above.

mod bot;

pub use bot::{BotOptions, BotResult, play_route};

use std::collections::HashMap;

use blockout_core::geom::{Aabb, Part, Shape};
use blockout_core::level::{JumpPad, Lift, Piece, Teleporter};
use blockout_core::{Level, Player, Role, build};
use glam::Vec3;
use rapier3d::control::{CharacterAutostep, CharacterLength, KinematicCharacterController};
use rapier3d::parry::query::{DefaultQueryDispatcher, ShapeCastOptions};
use rapier3d::prelude::*;

/// The physics step, in seconds.
const STEP: f32 = 1.0 / 120.0;
/// The fastest the player falls, in metres per second.
const TERMINAL: f32 = 50.0;
/// Below the level's lowest point by this much, the player has fallen out.
const FALL_LIMIT: f32 = 20.0;
/// `user_data` of colliders that hurt the player.
const DANGER: u128 = 1;

/// What the player is asked to do this frame.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MoveInput {
    /// Forward (+1) or back (-1).
    pub forward: f32,
    /// Right (+1) or left (-1).
    pub right: f32,
    pub run: bool,
    /// Held: a jump starts whenever the player is on the ground.
    pub jump: bool,
    pub crouch: bool,
    /// Fly through walls along the look direction, without gravity.
    pub fly: bool,
    /// Fly mode only: up (+1) or down (-1).
    pub up: f32,
    /// Facing in radians, 0 toward north, clockwise seen from above.
    pub yaw: f32,
    /// Looking up (positive) or down, in radians. Used when flying.
    pub pitch: f32,
}

/// Where the player is and how it moves.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PlayerState {
    pub feet: Vec3,
    pub velocity: Vec3,
    pub grounded: bool,
    pub crouched: bool,
    /// Touching a shape whose role is danger.
    pub in_danger: bool,
    /// More than 20 m below the level's lowest point.
    pub fell: bool,
    /// Chest deep in water: swimming.
    pub in_water: bool,
    /// Thrown by a jump pad, and not on the ground since.
    pub thrown: bool,
}

impl PlayerState {
    /// Where the player's eyes are. Crouching lowers them.
    pub fn eye(&self, player: &Player) -> Vec3 {
        let eye = if self.crouched {
            player.eye * 0.6
        } else {
            player.eye
        };
        self.feet + Vec3::Y * eye
    }
}

/// The level's shapes as colliders, and the player moving among them.
pub struct Sim {
    player: Player,
    bodies: RigidBodySet,
    colliders: ColliderSet,
    broad: BroadPhaseBvh,
    controller: KinematicCharacterController,
    state: PlayerState,
    /// Where the feet were a tick before [`Sim::state`].
    before: Vec3,
    /// Time not yet simulated: less than a tick.
    accumulator: f32,
    /// The lowest point of the level.
    lowest: f32,
    /// The ground speed the player keeps from step to step. On the ground it
    /// follows the input even against a wall or up steps (where the
    /// controller moves less than asked); [`PlayerState::velocity`] is what
    /// was achieved.
    momentum: Vec3,
    /// Seconds simulated, which the lifts go by.
    clock: f32,
    lifts: Vec<Mover>,
    pads: Vec<(usize, Aabb, JumpPad)>,
    teleporters: Vec<(usize, Aabb, Teleporter)>,
    water: Vec<Shape>,
    /// The way a teleporter turned the player, until someone asks.
    turned: Option<f32>,
    /// The piece the player last rode, and how many rides there were.
    last_ride: Option<(usize, u32)>,
    /// The jump pad that threw the player, while still touching it.
    on_pad: Option<usize>,
    /// The piece each collider is of.
    pieces: HashMap<ColliderHandle, usize>,
    /// The piece that kept the player from moving on in the last tick.
    blocked_by: Option<usize>,
}

/// A lift and its collider.
struct Mover {
    lift: Lift,
    collider: ColliderHandle,
    /// Its box where it starts, and how far it is from there now.
    start: Aabb,
    moved: Vec3,
}

impl Mover {
    fn now(&self) -> Aabb {
        Aabb::new(self.start.min + self.moved, self.start.max + self.moved)
    }
}

fn to_r(v: Vec3) -> Vector {
    Vector::new(v.x, v.y, v.z)
}

fn from_r(v: Vector) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

/// The unit direction for a facing, on the ground plane.
pub fn forward_dir(yaw: f32) -> Vec3 {
    Vec3::new(yaw.sin(), 0.0, -yaw.cos())
}

/// The direction to the player's right for a facing.
pub fn right_dir(yaw: f32) -> Vec3 {
    Vec3::new(yaw.cos(), 0.0, yaw.sin())
}

impl Sim {
    pub fn new(level: &Level) -> Sim {
        let built = build(level);
        let mut colliders = ColliderSet::new();
        let mut lifts = Vec::new();
        let mut water = Vec::new();
        let mut pieces = HashMap::new();
        for solid in &built.solids {
            if solid.role == Role::Water {
                water.push(solid.shape.clone());
            }
            if !solid.role.collides() {
                continue;
            }
            let data = if solid.role == Role::Danger {
                DANGER
            } else {
                0
            };
            let builder = match &solid.shape {
                Shape::Box(b) => {
                    let half = b.size() / 2.0;
                    Some(
                        ColliderBuilder::cuboid(half.x, half.y, half.z)
                            .translation(to_r(b.center())),
                    )
                }
                Shape::Wedge { .. } => {
                    let mut mesh = blockout_core::geom::Mesh::default();
                    solid.shape.mesh(&mut mesh);
                    let points: Vec<Vector> = mesh
                        .positions
                        .iter()
                        .map(|p| Vector::new(p[0], p[1], p[2]))
                        .collect();
                    ColliderBuilder::convex_hull(&points)
                }
                Shape::Cylinder { base, radius, h } => Some(
                    ColliderBuilder::cylinder(h / 2.0, *radius)
                        .translation(to_r(*base + Vec3::Y * (h / 2.0))),
                ),
                Shape::Hull(h) => {
                    let points: Vec<Vector> = h.corners.iter().map(|p| to_r(*p)).collect();
                    ColliderBuilder::convex_hull(&points)
                }
            };
            if let Some(builder) = builder {
                let collider = colliders.insert(builder.user_data(data).build());
                pieces.insert(collider, solid.piece);
                if solid.part == Part::Lift
                    && let Piece::Lift(lift) = &level.pieces[solid.piece]
                {
                    lifts.push(Mover {
                        lift: lift.clone(),
                        collider,
                        start: solid.shape.bounds(),
                        moved: Vec3::ZERO,
                    });
                }
            }
        }
        let bodies = RigidBodySet::new();
        let mut broad = BroadPhaseBvh::new();
        let handles: Vec<ColliderHandle> = colliders.iter().map(|(h, _)| h).collect();
        broad.update(
            &IntegrationParameters::default(),
            &colliders,
            &bodies,
            &handles,
            &[],
            &mut Vec::new(),
        );
        let player = level.player;
        let controller = KinematicCharacterController {
            up: Vector::Y,
            offset: CharacterLength::Absolute(0.02),
            slide: true,
            autostep: Some(CharacterAutostep {
                max_height: CharacterLength::Absolute(player.step),
                min_width: CharacterLength::Absolute(0.1),
                include_dynamic_bodies: false,
            }),
            max_slope_climb_angle: player.slope.to_radians(),
            min_slope_slide_angle: player.slope.to_radians(),
            snap_to_ground: Some(CharacterLength::Absolute(player.step.max(0.1))),
            ..KinematicCharacterController::default()
        };
        let lowest = built.bounds.map_or(0.0, |b| b.min.y);
        let (mut pads, mut teleporters) = (Vec::new(), Vec::new());
        for (i, piece) in level.pieces.iter().enumerate() {
            match piece {
                Piece::JumpPad(p) => {
                    let b = Aabb::footprint(p.x, p.y, p.z, p.w, p.h, p.d);
                    pads.push((i, b, p.clone()));
                }
                Piece::Teleporter(p) => {
                    let b = Aabb::footprint(p.x, p.y, p.z, p.w, p.h, p.d);
                    teleporters.push((i, b, p.clone()));
                }
                _ => {}
            }
        }
        Sim {
            player,
            bodies,
            colliders,
            broad,
            controller,
            state: PlayerState::default(),
            before: Vec3::ZERO,
            accumulator: 0.0,
            lowest,
            momentum: Vec3::ZERO,
            clock: 0.0,
            lifts,
            pads,
            teleporters,
            water,
            turned: None,
            last_ride: None,
            on_pad: None,
            pieces,
            blocked_by: None,
        }
    }

    /// The boxes of the lifts where they are now.
    pub fn lifts(&self) -> impl Iterator<Item = Aabb> + '_ {
        self.lifts.iter().map(Mover::now)
    }

    /// The facing a teleporter gave the player since the last call.
    pub fn take_turn(&mut self) -> Option<f32> {
        self.turned.take()
    }

    /// The player sizes the simulation uses.
    pub fn level_player(&self) -> Player {
        self.player
    }

    /// Puts the player at `feet`, standing still.
    pub fn spawn(&mut self, feet: Vec3) {
        self.state = PlayerState {
            feet,
            ..PlayerState::default()
        };
        self.before = feet;
        self.accumulator = 0.0;
        self.momentum = Vec3::ZERO;
    }

    pub fn state(&self) -> &PlayerState {
        &self.state
    }

    /// The state to draw. The player moves in ticks, which do not line up
    /// with frames, so drawing [`Sim::state`] would judder. This one is
    /// between the last two ticks, as far along as the time is.
    pub fn drawn(&self) -> PlayerState {
        PlayerState {
            feet: self.before.lerp(self.state.feet, self.accumulator / STEP),
            ..self.state
        }
    }

    /// Moves the player for `dt` seconds of input, or until it touches danger.
    pub fn step(&mut self, dt: f32, input: &MoveInput) -> &PlayerState {
        self.accumulator += dt.clamp(0.0, 0.1);
        while self.accumulator >= STEP {
            self.accumulator -= STEP;
            self.before = self.state.feet;
            self.tick(input);
            if self.state.in_danger {
                // Tell of it before the player can jump off again.
                self.accumulator %= STEP;
                break;
            }
        }
        &self.state
    }

    /// The first shape along a ray, and the point it hits.
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max: f32) -> Option<(f32, Vec3)> {
        let dir = dir.normalize_or_zero();
        if dir == Vec3::ZERO {
            return None;
        }
        let qp = self.queries();
        let ray = Ray::new(to_r(origin), to_r(dir));
        qp.cast_ray(&ray, max, true)
            .map(|(_, toi)| (toi, origin + dir * toi))
    }

    /// Whether there is ground within `max` under a point that does not hurt.
    fn safe_ground(&self, over: Vec3, max: f32) -> bool {
        let ray = Ray::new(to_r(over), to_r(Vec3::NEG_Y));
        self.queries()
            .cast_ray(&ray, max, true)
            .and_then(|(hit, _)| self.colliders.get(hit))
            .is_some_and(|co| co.user_data != DANGER)
    }

    /// Something right under the player holds them up. The controller also
    /// says so of an edge a few centimetres to the side, and a player
    /// falling past a railing would hang there in the air.
    fn held_up(&self, feet: Vec3, height: f32) -> bool {
        let (shape, pose) = self.capsule(feet, height, 0.0);
        let look = ShapeCastOptions {
            max_time_of_impact: 0.12,
            ..ShapeCastOptions::default()
        };
        self.queries()
            .cast_shape(&pose, to_r(Vec3::NEG_Y), shape.as_ref(), look)
            .is_some()
    }

    /// Where the body fits through on the way down from the height of the
    /// feet to `to`: right over it, or a little to a side when something is
    /// in the way there, such as a railing.
    fn drop_spot(&self, to: Vec3) -> Option<Vec3> {
        let from = self.state.feet.y + 0.05;
        let look = ShapeCastOptions {
            max_time_of_impact: (from - to.y - self.player.step).max(0.0),
            ..ShapeCastOptions::default()
        };
        let sides = (0..8).map(|i| forward_dir(i as f32 * std::f32::consts::FRAC_PI_4));
        let sides: Vec<Vec3> = sides.collect();
        std::iter::once(Vec3::ZERO)
            .chain([0.25, 0.5].into_iter().flat_map(|far| {
                let sides = sides.iter();
                sides.map(move |side| *side * far)
            }))
            .map(|off| (to + off).with_y(from))
            .find(|at| {
                let (shape, pose) = self.capsule(*at, self.player.height, 0.02);
                self.queries()
                    .cast_shape(&pose, to_r(Vec3::NEG_Y), shape.as_ref(), look)
                    .is_none()
            })
    }

    /// Standing there, the player would touch danger.
    pub fn danger_at(&self, feet: Vec3) -> bool {
        let height = self.height(self.state.crouched);
        self.overlaps(feet, height, 0.05, |co| co.user_data == DANGER)
    }

    /// Without steering, a thrown player's feet get into `goal`, or the
    /// player into another jump pad, before there is anything to land on.
    fn flies_into(&self, goal: Option<Aabb>) -> bool {
        const DT: f32 = 0.05;
        let (mut at, mut v) = (self.state.feet, self.state.velocity);
        let r = Vec3::new(self.player.radius, 0.0, self.player.radius);
        let touches = |at: Vec3, b: &Aabb| {
            at.cmpgt(b.min - r - Vec3::Y * self.player.height).all() && at.cmplt(b.max + r).all()
        };
        let from = self.last_ride.map(|(piece, _)| piece);
        for _ in 0..120 {
            v.y -= self.player.gravity * DT;
            let next = at + v * DT;
            let way = next - at;
            if self
                .raycast(at + Vec3::Y * self.player.height * 0.5, way, way.length())
                .is_some()
            {
                return false;
            }
            at = next;
            // Falling back on the one it comes from leads nowhere.
            let pad = |(i, b, _): &(usize, Aabb, JumpPad)| {
                Some(*i) != from && touches(at, b) && !touches(self.state.feet, b)
            };
            if goal.is_some_and(|b| at.clamp(b.min, b.max) == at) || self.pads.iter().any(pad) {
                return true;
            }
        }
        false
    }

    fn queries(&self) -> QueryPipeline<'_> {
        self.broad.as_query_pipeline(
            &DefaultQueryDispatcher,
            &self.bodies,
            &self.colliders,
            QueryFilter::default(),
        )
    }

    /// The capsule's height when standing or crouched.
    fn height(&self, crouched: bool) -> f32 {
        let p = &self.player;
        if crouched {
            (p.height * 0.6).max(2.0 * p.radius + 0.1)
        } else {
            p.height
        }
    }

    /// The capsule for a height, and its pose with the feet at `feet`.
    fn capsule(&self, feet: Vec3, height: f32, grow: f32) -> (SharedShape, Pose) {
        let r = self.player.radius;
        let half = (height / 2.0 - r).max(0.01);
        let shape = SharedShape::capsule_y(half, r + grow);
        let pose = Pose::from_translation(to_r(feet + Vec3::Y * (height / 2.0)));
        (shape, pose)
    }

    /// The capsule at `feet` would overlap a collider for which `pick` is true.
    fn overlaps(
        &self,
        feet: Vec3,
        height: f32,
        grow: f32,
        pick: impl Fn(&Collider) -> bool,
    ) -> bool {
        let (shape, pose) = self.capsule(feet, height, grow);
        let qp = self.queries();
        qp.intersect_shape(pose, shape.as_ref())
            .any(|(_, co)| pick(co))
    }

    /// The player's body, as a box, touches `b`.
    fn touches(&self, b: &Aabb) -> bool {
        let r = self.player.radius;
        let feet = self.state.feet;
        let height = self.height(self.state.crouched);
        feet.x + r > b.min.x
            && feet.x - r < b.max.x
            && feet.z + r > b.min.z
            && feet.z - r < b.max.z
            && feet.y < b.max.y
            && feet.y + height > b.min.y
    }

    fn rode(&mut self, piece: usize) {
        let n = self.last_ride.map_or(0, |(_, n)| n);
        self.last_ride = Some((piece, n + 1));
    }

    /// How fast the player gains speed in the air, in m/s².
    fn air_accel(&self) -> f32 {
        self.player.run.max(self.player.walk) / 0.1 * 0.3
    }

    /// The lift the player stands on.
    fn lift_under(&self) -> Option<usize> {
        let s = &self.state;
        let r = self.player.radius * 0.5;
        self.lifts.iter().position(|l| {
            let b = l.now();
            (s.feet.y - b.max.y).abs() < 0.12
                && s.velocity.y <= 0.0
                && s.feet.x > b.min.x - r
                && s.feet.x < b.max.x + r
                && s.feet.z > b.min.z - r
                && s.feet.z < b.max.z + r
        })
    }

    /// Moves the lifts on by a tick, with the player if they stand on one.
    fn move_lifts(&mut self, carry: bool) {
        self.clock += STEP;
        if self.lifts.is_empty() {
            return;
        }
        let under = self.lift_under().filter(|_| carry);
        let mut handles = Vec::new();
        for (i, l) in self.lifts.iter_mut().enumerate() {
            let to = l.lift.moved(self.clock);
            let by = to - l.moved;
            if by == Vec3::ZERO {
                continue;
            }
            l.moved = to;
            if let Some(c) = self.colliders.get_mut(l.collider) {
                c.set_translation(to_r(l.start.center() + to));
            }
            handles.push(l.collider);
            if under == Some(i) {
                self.state.feet += by;
            }
        }
        if handles.is_empty() {
            return;
        }
        self.broad.update(
            &IntegrationParameters::default(),
            &self.colliders,
            &self.bodies,
            &handles,
            &[],
            &mut Vec::new(),
        );
        // One that comes up under a jumping player takes them along.
        if carry && under.is_none() {
            let feet = self.state.feet;
            let lift = self
                .lifts
                .iter()
                .map(Mover::now)
                .find(|b| self.touches(b) && feet.y > b.max.y - self.player.step);
            if let Some(b) = lift {
                self.state.feet.y = b.max.y + 0.02;
            }
        }
    }

    /// Jump pads and teleporters the player touches. A pad throws once, and
    /// again when that did not get the player away. True when one did now.
    fn carry(&mut self) -> bool {
        let pad = self.pads.iter().find(|(_, b, _)| self.touches(b));
        self.on_pad = self.on_pad.filter(|i| pad.is_some_and(|p| p.0 == *i));
        let again = !self.state.thrown || self.state.velocity.y <= 0.0;
        let pad = pad.filter(|(i, ..)| again || self.on_pad != Some(*i));
        let threw = pad.is_some();
        if let Some((i, _, pad)) = pad {
            // To the top of its arc, wherever the player steps on it.
            let feet = self.state.feet;
            let here = JumpPad {
                x: feet.x,
                y: feet.y,
                z: feet.z,
                ..pad.clone()
            };
            let (v, _) = here.launch(self.player.gravity);
            let i = *i;
            if self.on_pad != Some(i) {
                self.rode(i);
            }
            self.on_pad = Some(i);
            self.state.velocity = v;
            self.momentum = Vec3::new(v.x, 0.0, v.z);
            self.state.grounded = false;
            self.state.thrown = true;
        }
        let gate = self.teleporters.iter().find(|(_, b, _)| self.touches(b));
        if let Some((i, _, t)) = gate {
            let to = Vec3::new(t.to_x, t.to_y + 0.05, t.to_z);
            let yaw = t.facing.to_radians();
            let i = *i;
            self.rode(i);
            self.state.feet = to;
            // Not drawn on the way there.
            self.before = to;
            self.momentum = forward_dir(yaw) * self.player.run;
            self.state.velocity = self.momentum;
            self.state.grounded = false;
            self.state.thrown = false;
            self.turned = Some(yaw);
        }
        threw
    }

    fn tick(&mut self, input: &MoveInput) {
        self.move_lifts(!input.fly);
        let mut fresh_throw = false;
        if !input.fly {
            fresh_throw = self.carry() && self.state.thrown;
        }
        let p = self.player;
        let dt = STEP;
        let mut s = self.state;

        if input.fly {
            let look = Vec3::new(
                input.yaw.sin() * input.pitch.cos(),
                input.pitch.sin(),
                -input.yaw.cos() * input.pitch.cos(),
            );
            let mut wish =
                look * input.forward + right_dir(input.yaw) * input.right + Vec3::Y * input.up;
            if wish.length() > 1.0 {
                wish = wish.normalize();
            }
            let speed = if input.run { p.run * 2.5 } else { p.run };
            s.velocity = wish * speed;
            self.momentum = Vec3::ZERO;
            s.feet += s.velocity * dt;
            s.grounded = false;
            s.crouched = false;
            s.in_danger = false;
            s.fell = false;
            s.in_water = false;
            s.thrown = false;
            self.state = s;
            return;
        }

        // Crouching: stand back up only where there is room.
        if input.crouch {
            s.crouched = true;
        } else if s.crouched
            && !self.overlaps(s.feet + Vec3::Y * 0.03, p.height - 0.03, -0.02, |_| true)
        {
            s.crouched = false;
        }

        let mut wish = forward_dir(input.yaw) * input.forward + right_dir(input.yaw) * input.right;
        if wish.length() > 1.0 {
            wish = wish.normalize();
        }
        let speed = if s.crouched {
            p.walk * 0.5
        } else if input.run {
            p.run
        } else {
            p.walk
        };
        let chest = s.feet + Vec3::Y * (self.height(s.crouched) * 0.6);
        s.in_water = self.water.iter().any(|w| w.contains(chest));
        let speed = if s.in_water { speed * 0.6 } else { speed };
        let target = wish * speed;
        // Full speed in about a tenth of a second on the ground; much less
        // control in the air.
        let accel = if s.grounded {
            p.run.max(p.walk) / 0.1
        } else {
            self.air_accel()
        };
        let horiz = self.momentum;
        let diff = target - horiz;
        let change = accel * dt;
        let horiz = if s.thrown {
            // Nothing slows the player down in a throw. Steering only adds
            // speed, up to running speed in that direction.
            let missing = speed - horiz.dot(wish);
            horiz + wish * missing.clamp(0.0, speed * dt)
        } else if diff.length() <= change {
            target
        } else {
            horiz + diff.normalize() * change
        };
        let mut vy = s.velocity.y;
        if fresh_throw {
            s.grounded = false;
        } else if s.in_water && (input.jump || !s.grounded) {
            // Swim up, dive, or sink slowly.
            let to = match (input.jump, input.crouch) {
                (true, _) => p.walk * 0.8,
                (_, true) => -p.walk * 0.8,
                _ => -0.8,
            };
            vy += (to - vy).clamp(-p.gravity * dt, p.gravity * dt);
            s.grounded = false;
        } else if s.grounded && input.jump && !s.crouched {
            vy = p.jump_speed();
            s.grounded = false;
        } else if s.grounded {
            vy = 0.0;
        } else {
            vy = (vy - p.gravity * dt).max(-TERMINAL);
        }

        // Snapping to the ground keeps the player on slopes and steps down;
        // pressing down every step as well sinks the capsule into the floor.
        let desired = Vec3::new(horiz.x, vy, horiz.z) * dt;
        let height = self.height(s.crouched);
        let (shape, pose) = self.capsule(s.feet, height, 0.0);
        let mut controller = self.controller;
        if !s.grounded || Vec3::new(desired.x, 0.0, desired.z).length() < 1e-4 {
            // Snap only while walking on the ground: in the air it would
            // cancel a take-off, and standing still it pushes the feet into
            // the floor every other step.
            controller.snap_to_ground = None;
        }
        let mut hits = Vec::new();
        let moved = {
            let qp = self.queries();
            controller.move_shape(dt, &qp, shape.as_ref(), &pose, to_r(desired), |c| {
                hits.push((c.handle, c.hit.normal1.y));
            })
        };
        let applied = from_r(moved.translation);
        // Sliding along a wall or up a step is no obstacle.
        let (want, got) = (desired.with_y(0.0).length(), applied.with_y(0.0).length());
        let held = want > 1e-4 && got < want * 0.6;
        let bumped = vy > 0.0 && applied.y < desired.y * 0.5;
        self.blocked_by = hits
            .iter()
            .filter(|(_, up)| (held && up.abs() < 0.6) || (bumped && up.abs() > 0.6))
            .find_map(|(c, _)| self.pieces.get(c).copied());
        s.feet += applied;
        s.grounded = moved.grounded && vy <= 0.0 && self.held_up(s.feet, height);
        if vy > 0.0 && applied.y < desired.y * 0.5 {
            // Hit a ceiling.
            vy = 0.0;
        }
        if s.grounded {
            vy = 0.0;
            s.thrown = false;
        }
        // In the air, hitting something takes the speed away.
        let got = Vec3::new(applied.x, 0.0, applied.z) / dt;
        if s.in_water && input.jump && horiz.length() > 0.1 && got.length() < horiz.length() * 0.5 {
            // Against the edge of a pool: climb out, from chest deep to half
            // a metre above the water.
            vy = (2.0 * p.gravity * (p.height * 0.6 + 0.5)).sqrt();
        }
        self.momentum = if s.grounded || got.length() >= horiz.length() * 0.999 {
            horiz
        } else {
            got
        };
        s.velocity = Vec3::new(got.x, vy, got.z);
        s.in_danger = self.danger_at(s.feet);
        s.fell = s.feet.y < self.lowest - FALL_LIMIT;
        self.state = s;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockout_core::level::{Block, Dir, Piece, Preset, Room, Stairs};

    pub(crate) fn floor_level() -> Level {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(Piece::Room(Room {
            name: "a".into(),
            w: 20.0,
            d: 20.0,
            ..Room::default()
        }));
        l
    }

    fn run(sim: &mut Sim, seconds: f32, input: MoveInput) {
        let frames = (seconds * 60.0) as usize;
        for _ in 0..frames {
            sim.step(1.0 / 60.0, &input);
        }
    }

    fn block(name: &str, at: [f32; 3], size: [f32; 3], role: Role) -> Piece {
        Piece::Block(Block {
            name: name.into(),
            x: at[0],
            y: at[1],
            z: at[2],
            w: size[0],
            h: size[1],
            d: size[2],
            role,
            ..Block::default()
        })
    }

    #[test]
    fn a_jump_pad_throws_the_feet_to_the_top_of_its_arc_and_no_input_is_needed() {
        let mut level = floor_level();
        level.pieces.push(Piece::JumpPad(JumpPad {
            name: "pad".into(),
            z: 5.0,
            to_y: 6.0,
            to_z: 0.0,
            ..JumpPad::default()
        }));
        let mut sim = Sim::new(&level);
        sim.spawn(Vec3::new(0.0, 0.0, 5.0));
        let (mut top, mut at) = (0.0, 0.0);
        for _ in 0..200 {
            let s = *sim.step(1.0 / 60.0, &MoveInput::default());
            if s.feet.y > top {
                (top, at) = (s.feet.y, s.feet.z);
            }
        }
        assert!((top - 6.0).abs() < 0.25, "{top}");
        assert!(at.abs() < 0.4, "{at}");
        // As far again beyond the top.
        let end = sim.state();
        assert!(
            end.grounded && !end.thrown && (end.feet.z + 5.0).abs() < 0.8,
            "{end:?}"
        );
    }

    #[test]
    fn a_jump_pad_throws_to_the_same_top_from_anywhere_on_it() {
        let mut level = floor_level();
        level.pieces.push(Piece::JumpPad(JumpPad {
            name: "pad".into(),
            z: 5.0,
            h: 2.0,
            to_y: 6.0,
            to_z: 0.0,
            ..JumpPad::default()
        }));
        let half = JumpPad::default().w / 2.0;
        for from in [
            Vec3::new(0.0, 0.0, 5.0),
            Vec3::new(half, 0.0, 5.0 + half),
            Vec3::new(0.0, 1.5, 5.0),
        ] {
            let mut sim = Sim::new(&level);
            sim.spawn(from);
            let mut top = Vec3::ZERO;
            for _ in 0..90 {
                let s = *sim.step(1.0 / 60.0, &MoveInput::default());
                if s.feet.y > top.y {
                    top = s.feet;
                }
            }
            let off = top.distance(Vec3::new(0.0, 6.0, 0.0));
            assert!(off < 0.5, "from {from}: {top}");
        }
    }

    #[test]
    fn a_teleporter_puts_the_player_at_its_way_out_and_turns_them() {
        let mut level = floor_level();
        level.pieces.push(Piece::Teleporter(Teleporter {
            name: "gate".into(),
            z: -4.0,
            to_x: 7.0,
            to_z: 7.0,
            facing: 90.0,
            ..Teleporter::default()
        }));
        let mut sim = Sim::new(&level);
        sim.spawn(Vec3::ZERO);
        let walk = MoveInput {
            forward: 1.0,
            ..MoveInput::default()
        };
        let mut turn = None;
        for _ in 0..120 {
            sim.step(1.0 / 60.0, &walk);
            turn = turn.or(sim.take_turn());
            if turn.is_some() {
                break;
            }
        }
        assert!((turn.unwrap().to_degrees() - 90.0).abs() < 0.01);
        assert!(sim.state().feet.distance(Vec3::new(7.0, 0.0, 7.0)) < 0.5);
        // Not drawn on the way there.
        assert!(sim.drawn().feet.distance(Vec3::new(7.0, 0.0, 7.0)) < 0.5);
    }

    #[test]
    fn a_lift_carries_the_player_up_and_back_down() {
        let mut level = floor_level();
        level.pieces.push(Piece::Lift(Lift {
            name: "lift".into(),
            ..Lift::default()
        }));
        let mut sim = Sim::new(&level);
        sim.spawn(Vec3::new(0.0, 0.3, 0.0));
        // Waits 1.5 s, goes 3 m up in 2 s, waits, and comes back.
        run(&mut sim, 1.4, MoveInput::default());
        assert!(
            (sim.state().feet.y - 0.25).abs() < 0.08,
            "{:?}",
            sim.state()
        );
        run(&mut sim, 2.8, MoveInput::default());
        assert!(
            (sim.state().feet.y - 3.25).abs() < 0.08,
            "{:?}",
            sim.state()
        );
        assert!(sim.state().grounded);
        run(&mut sim, 3.0, MoveInput::default());
        assert!(
            (sim.state().feet.y - 0.25).abs() < 0.08,
            "{:?}",
            sim.state()
        );
    }

    #[test]
    fn the_player_swims_up_in_water_and_climbs_out() {
        // A pool 4 m deep: the floor around it is at 4 m.
        let mut level = Level::new("t", Preset::Fps);
        level.pieces.push(block(
            "bottom",
            [0.0, -1.0, 0.0],
            [20.0, 1.0, 20.0],
            Role::Floor,
        ));
        level.pieces.push(block(
            "side",
            [0.0, 0.0, -7.0],
            [20.0, 4.0, 6.0],
            Role::Solid,
        ));
        level.pieces.push(block(
            "pool",
            [0.0, 0.0, 3.0],
            [20.0, 3.8, 14.0],
            Role::Water,
        ));
        let mut sim = Sim::new(&level);
        sim.spawn(Vec3::new(0.0, 0.0, 2.0));
        run(&mut sim, 0.2, MoveInput::default());
        assert!(sim.state().in_water);
        let up = MoveInput {
            forward: 1.0,
            jump: true,
            ..MoveInput::default()
        };
        let mut out = false;
        for _ in 0..600 {
            let s = *sim.step(1.0 / 60.0, &up);
            out |= s.feet.y > 3.9 && s.feet.z < -4.2;
        }
        assert!(out, "{:?}", sim.state());
    }

    #[test]
    fn the_player_walks_up_a_sloped_brush_and_not_through_it() {
        let mut level = floor_level();
        // Turned by 30 degrees, so nothing about it lines up with the axes.
        let turn = |x: f32, z: f32| {
            let (s, c) = 30f32.to_radians().sin_cos();
            [x * c - z * s, x * s + z * c]
        };
        let mut points = Vec::new();
        for (x, y, z) in [
            (-1.5, 0.0, 3.0),
            (1.5, 0.0, 3.0),
            (-1.5, 0.0, -3.0),
            (1.5, 0.0, -3.0),
            (-1.5, 2.0, -3.0),
            (1.5, 2.0, -3.0),
        ] {
            let [x, z] = turn(x, z);
            points.push([x, y, z]);
        }
        level.pieces.push(Piece::Brush(blockout_core::level::Brush {
            name: "slope".into(),
            points,
            ..Default::default()
        }));
        let mut sim = Sim::new(&level);
        let [x, z] = turn(0.0, 5.0);
        sim.spawn(Vec3::new(x, 0.0, z));
        let up = MoveInput {
            forward: 1.0,
            yaw: 30f32.to_radians(),
            ..MoveInput::default()
        };
        run(&mut sim, 1.6, up);
        let feet = sim.state().feet;
        assert!(feet.y > 1.0 && feet.y < 2.1, "{feet}");
    }

    #[test]
    fn the_headless_player_takes_pads_teleporters_and_lifts() {
        use blockout_core::level::Marker;
        use blockout_core::level::MarkerType;
        let shelf = |y: f32, z: f32| {
            block(
                &format!("shelf{y}"),
                [0.0, y - 0.5, z],
                [8.0, 0.5, 6.0],
                Role::Floor,
            )
        };
        let marker = |t: MarkerType, y: f32, z: f32| {
            Piece::Marker(Marker {
                name: t.name().into(),
                marker: t,
                y,
                z,
                x: 2.0,
                ..Marker::default()
            })
        };
        let ways: [Piece; 3] = [
            Piece::JumpPad(JumpPad {
                name: "pad".into(),
                z: 2.0,
                to_y: 7.5,
                to_z: -7.0,
                ..JumpPad::default()
            }),
            Piece::Teleporter(Teleporter {
                name: "gate".into(),
                z: 2.0,
                to_x: -2.0,
                to_y: 6.0,
                to_z: -12.0,
                ..Teleporter::default()
            }),
            Piece::Lift(Lift {
                name: "lift".into(),
                z: -7.9,
                to_y: 5.75,
                to_z: -7.9,
                ..Lift::default()
            }),
        ];
        for way in ways {
            let mut level = floor_level();
            level.pieces.push(shelf(6.0, -12.0));
            level.pieces.push(marker(MarkerType::Start, 0.0, 8.0));
            level.pieces.push(marker(MarkerType::Goal, 6.0, -13.0));
            let name = way.name().to_string();
            assert!(blockout_core::check(&level).route.is_none());
            level.pieces.push(way);
            let route = blockout_core::check(&level)
                .route
                .unwrap_or_else(|| panic!("no way by {name}"));
            assert_eq!(route.rides, 1, "{name}");
            let points: Vec<Vec3> = route.points.iter().map(|p| Vec3::from(*p)).collect();
            let got = play_route(
                &level,
                Vec3::new(2.0, 0.0, 8.0),
                &points,
                &BotOptions::default(),
            );
            assert!(got.complete, "{name}: {} {:?}", got.message, route.points);
        }
    }

    #[test]
    fn gravity_pulls_the_player_onto_the_floor() {
        let mut sim = Sim::new(&floor_level());
        sim.spawn(Vec3::new(0.0, 2.0, 0.0));
        run(&mut sim, 2.0, MoveInput::default());
        let s = sim.state();
        assert!(s.grounded);
        assert!(s.feet.y.abs() < 0.08, "{}", s.feet.y);
    }

    #[test]
    fn the_player_walks_at_walking_speed() {
        let level = floor_level();
        let mut sim = Sim::new(&level);
        sim.spawn(Vec3::new(0.0, 0.0, 5.0));
        run(&mut sim, 0.5, MoveInput::default());
        let z0 = sim.state().feet.z;
        run(
            &mut sim,
            1.0,
            MoveInput {
                forward: 1.0,
                ..MoveInput::default()
            },
        );
        let moved = z0 - sim.state().feet.z;
        let walk = level.player.walk;
        assert!(moved > walk * 0.85 && moved < walk * 1.05, "{moved}");
    }

    #[test]
    fn a_jump_lifts_the_feet_about_the_jump_height() {
        let level = floor_level();
        let mut sim = Sim::new(&level);
        sim.spawn(Vec3::ZERO);
        run(&mut sim, 0.5, MoveInput::default());
        let mut top: f32 = 0.0;
        sim.step(
            1.0 / 60.0,
            &MoveInput {
                jump: true,
                ..MoveInput::default()
            },
        );
        for _ in 0..120 {
            top = top.max(sim.step(1.0 / 60.0, &MoveInput::default()).feet.y);
        }
        let j = level.player.jump;
        assert!((top - j).abs() < 0.15, "jumped {top}, expected {j}");
        assert!(sim.state().grounded);
    }

    #[test]
    fn a_wall_stops_the_player() {
        let mut sim = Sim::new(&floor_level());
        sim.spawn(Vec3::new(0.0, 0.0, 0.0));
        run(
            &mut sim,
            4.0,
            MoveInput {
                forward: 1.0,
                run: true,
                ..MoveInput::default()
            },
        );
        // The north wall's inner face is at z = -10 + 0.125.
        let z = sim.state().feet.z;
        assert!(z > -10.0 && z < -9.0, "{z}");
    }

    #[test]
    fn the_player_walks_up_stairs_built_with_default_sizes() {
        let mut level = floor_level();
        // Stairs from z = 0.5 up to z = -4.5, and a landing beyond them.
        level.pieces.push(Piece::Stairs(Stairs {
            name: "s".into(),
            z: -2.0,
            ..Stairs::default()
        }));
        level.pieces.push(Piece::Block(Block {
            name: "landing".into(),
            z: -5.5,
            w: 2.0,
            d: 2.0,
            h: 3.0,
            ..Block::default()
        }));
        let mut sim = Sim::new(&level);
        sim.spawn(Vec3::new(0.0, 0.0, 2.0));
        let input = MoveInput {
            forward: 1.0,
            ..MoveInput::default()
        };
        // At walking speed the 6.5 m to the landing take under 1.5 s on
        // flat ground; allow some slowing on the steps.
        run(&mut sim, 2.2, input);
        let s = sim.state();
        assert!(s.feet.y > 2.9, "only climbed to {}", s.feet.y);
        assert!(s.grounded);
    }

    #[test]
    fn the_player_walks_up_a_gentle_ramp_but_not_a_steep_one() {
        use blockout_core::level::Ramp;
        for (h, climbs) in [(1.0, true), (4.0, false)] {
            let mut level = floor_level();
            level.pieces.push(Piece::Ramp(Ramp {
                name: "r".into(),
                z: -2.0,
                w: 2.0,
                d: 4.0,
                h,
                up: Dir::North,
                ..Ramp::default()
            }));
            let mut sim = Sim::new(&level);
            sim.spawn(Vec3::new(0.0, 0.0, 2.0));
            let mut top: f32 = 0.0;
            for _ in 0..90 {
                let s = sim.step(
                    1.0 / 60.0,
                    &MoveInput {
                        forward: 1.0,
                        ..MoveInput::default()
                    },
                );
                top = top.max(s.feet.y);
            }
            assert_eq!(top > h - 0.2, climbs, "ramp {h} m high: reached {top}");
        }
    }

    #[test]
    fn the_headless_player_jumps_over_danger_that_has_no_way_around() {
        use blockout_core::level::{Marker, MarkerType};
        let mut level = floor_level();
        level.pieces.push(block(
            "lava",
            [0.0, 0.0, 0.0],
            [20.0, 0.1, 1.5],
            Role::Danger,
        ));
        for (t, z) in [(MarkerType::Start, 7.0), (MarkerType::Goal, -7.0)] {
            level.pieces.push(Piece::Marker(Marker {
                name: t.name().into(),
                marker: t,
                z,
                ..Marker::default()
            }));
        }
        let route = blockout_core::check(&level).route.unwrap();
        assert_eq!(route.jumps, 1);
        let points: Vec<Vec3> = route.points.iter().map(|p| Vec3::from(*p)).collect();
        let got = play_route(
            &level,
            Vec3::new(0.0, 0.0, 7.0),
            &points,
            &BotOptions::default(),
        );
        assert!(got.complete, "{} {:?}", got.message, route.points);
    }

    #[test]
    fn standing_on_danger_is_noticed() {
        let mut level = floor_level();
        level.pieces.push(Piece::Block(Block {
            name: "lava".into(),
            w: 4.0,
            d: 4.0,
            h: 0.1,
            role: Role::Danger,
            ..Block::default()
        }));
        let mut sim = Sim::new(&level);
        sim.spawn(Vec3::new(0.0, 1.0, 0.0));
        run(&mut sim, 1.0, MoveInput::default());
        assert!(sim.state().in_danger);
        sim.spawn(Vec3::new(6.0, 0.0, 6.0));
        run(&mut sim, 0.5, MoveInput::default());
        assert!(!sim.state().in_danger);
    }

    #[test]
    fn falling_out_of_the_level_is_noticed() {
        let mut level = Level::new("t", Preset::Fps);
        level.pieces.push(Piece::Room(Room {
            name: "p".into(),
            walls: false,
            w: 4.0,
            d: 4.0,
            ..Room::default()
        }));
        let mut sim = Sim::new(&level);
        sim.spawn(Vec3::new(10.0, 0.0, 0.0));
        run(&mut sim, 3.0, MoveInput::default());
        assert!(sim.state().fell);
    }

    #[test]
    fn a_ray_down_hits_the_floor() {
        let sim = Sim::new(&floor_level());
        let (d, hit) = sim
            .raycast(Vec3::new(1.0, 5.0, 1.0), Vec3::NEG_Y, 100.0)
            .unwrap();
        assert!((d - 5.0).abs() < 1e-3);
        assert!(hit.y.abs() < 1e-3);
    }

    #[test]
    fn crouching_lowers_the_eyes() {
        let level = floor_level();
        let mut sim = Sim::new(&level);
        sim.spawn(Vec3::ZERO);
        run(
            &mut sim,
            0.2,
            MoveInput {
                crouch: true,
                ..MoveInput::default()
            },
        );
        let s = *sim.state();
        assert!(s.crouched);
        assert!(s.eye(&level.player).y < level.player.eye * 0.7);
        run(&mut sim, 0.2, MoveInput::default());
        assert!(!sim.state().crouched);
    }

    #[test]
    fn facing_east_moves_toward_plus_x() {
        let f = forward_dir(std::f32::consts::FRAC_PI_2);
        assert!((f - Vec3::X).length() < 1e-5);
        let r = right_dir(0.0);
        assert!((r - Vec3::X).length() < 1e-5);
        let _ = Dir::North;
    }

    #[test]
    fn the_drawn_player_moves_evenly_when_frames_and_ticks_do_not_line_up() {
        let mut level = Level::new("floor", Preset::Fps);
        level.pieces.push(Piece::Room(Room {
            name: "yard".into(),
            w: 60.0,
            d: 60.0,
            walls: false,
            ..Room::default()
        }));
        let mut sim = Sim::new(&level);
        sim.spawn(Vec3::new(0.0, 0.0, 20.0));
        let forward = MoveInput {
            forward: 1.0,
            ..MoveInput::default()
        };
        // 100 frames a second against 120 ticks.
        let dt = 0.01;
        for _ in 0..100 {
            sim.step(dt, &forward);
        }
        let mut last = sim.drawn().feet.z;
        for _ in 0..50 {
            sim.step(dt, &forward);
            let now = sim.drawn().feet.z;
            let want = level.player.walk * dt;
            assert!((last - now - want).abs() < want * 0.05, "{}", last - now);
            last = now;
        }
    }

    #[test]
    fn a_player_falling_past_a_railing_does_not_hang_on_it() {
        let mut l = floor_level();
        l.pieces.push(Piece::Block(Block {
            name: "rail".into(),
            w: 4.0,
            h: 3.0,
            d: 0.15,
            ..Block::default()
        }));
        // 5 cm between the body and the rail, whose face is at 0.075.
        for gap in [0.03, 0.05, 0.07] {
            let mut sim = Sim::new(&l);
            sim.spawn(Vec3::new(0.0, 4.0, 0.075 + l.player.radius + gap));
            run(&mut sim, 1.5, MoveInput::default());
            let feet = sim.state().feet;
            assert!(feet.y < 0.1, "gap {gap}: hangs at {feet}");
        }
    }

    #[test]
    fn a_jump_is_as_high_as_the_player_sizes_say() {
        let l = floor_level();
        let mut sim = Sim::new(&l);
        sim.spawn(Vec3::ZERO);
        run(&mut sim, 0.5, MoveInput::default());
        let floor = sim.state().feet.y;
        let mut top = floor;
        for i in 0..60 {
            let input = MoveInput {
                jump: i == 0,
                ..MoveInput::default()
            };
            top = top.max(sim.step(1.0 / 60.0, &input).feet.y);
        }
        assert!(
            (0.0..0.05).contains(&(top - floor - l.player.jump)),
            "{}",
            top - floor
        );
    }

    #[test]
    fn the_way_down_a_shaft_keeps_clear_of_its_railing() {
        let mut l = floor_level();
        l.pieces.push(Piece::Block(Block {
            name: "rail".into(),
            z: 0.3,
            w: 4.0,
            h: 5.0,
            d: 0.15,
            ..Block::default()
        }));
        let mut sim = Sim::new(&l);
        sim.spawn(Vec3::new(-1.0, 4.0, 0.0));
        let at = sim.drop_spot(Vec3::ZERO).expect("there is room beside it");
        assert!(at.z < -0.1, "{at}");
        // In the open it is straight down.
        let open = sim.drop_spot(Vec3::new(0.0, 0.0, -3.0)).unwrap();
        assert_eq!((open.x, open.z), (0.0, -3.0));
    }

    #[test]
    fn a_long_fall_onto_danger_hurts_at_the_first_touch() {
        for high in [3.0, 8.0, 12.6, 20.0] {
            let mut level = floor_level();
            level
                .pieces
                .push(block("lava", [0.0; 3], [18.0, 1.0, 18.0], Role::Danger));
            let mut sim = Sim::new(&level);
            sim.spawn(Vec3::new(0.0, high, 0.0));
            let jump = MoveInput {
                jump: true,
                ..MoveInput::default()
            };
            let mut top = f32::INFINITY;
            for i in 0..300 {
                // Jump is held only once the fall has begun.
                let input = if i < 20 { MoveInput::default() } else { jump };
                let s = *sim.step(1.0 / 60.0, &input);
                assert!(s.feet.y <= top, "from {high} m it jumped off the lava");
                top = s.feet.y;
                if s.in_danger {
                    break;
                }
            }
            assert!(sim.state().in_danger, "from {high} m");
        }
    }
}

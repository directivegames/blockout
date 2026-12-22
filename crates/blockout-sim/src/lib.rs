//! Player movement for play mode, and a headless player for the `play`
//! command. Movement uses Rapier's character controller (Rapier is a Rust
//! physics library): it climbs steps, walks slopes up to the player's limit
//! and stays on the ground. Every shape of the level is a fixed collider.
//!
//! Positions in this crate's API are the player's feet. Facing (`yaw`) is
//! in radians, 0 toward north (-Z), growing clockwise seen from above.

mod bot;

pub use bot::{BotOptions, BotResult, play_route};

use blockout_core::geom::Shape;
use blockout_core::{Level, Player, Role, build};
use glam::Vec3;
use rapier3d::control::{CharacterAutostep, CharacterLength, KinematicCharacterController};
use rapier3d::parry::query::DefaultQueryDispatcher;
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
        for solid in &built.solids {
            if !solid.role.collides() {
                continue;
            }
            let data = if solid.role == Role::Danger {
                DANGER
            } else {
                0
            };
            let builder = match solid.shape {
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
                    ColliderBuilder::cylinder(h / 2.0, radius)
                        .translation(to_r(base + Vec3::Y * (h / 2.0))),
                ),
            };
            if let Some(builder) = builder {
                colliders.insert(builder.user_data(data).build());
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
        }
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

    /// Moves the player for `dt` seconds of input.
    pub fn step(&mut self, dt: f32, input: &MoveInput) -> &PlayerState {
        self.accumulator += dt.clamp(0.0, 0.1);
        while self.accumulator >= STEP {
            self.accumulator -= STEP;
            self.before = self.state.feet;
            self.tick(input);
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

    fn tick(&mut self, input: &MoveInput) {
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
        let target = wish * speed;
        // Full speed in about a tenth of a second on the ground; much less
        // control in the air.
        let mut accel = p.run.max(p.walk) / 0.1;
        if !s.grounded {
            accel *= 0.3;
        }
        let horiz = self.momentum;
        let diff = target - horiz;
        let change = accel * dt;
        let horiz = if diff.length() <= change {
            target
        } else {
            horiz + diff.normalize() * change
        };
        let mut vy = s.velocity.y;
        if s.grounded && input.jump && !s.crouched {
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
        let moved = {
            let qp = self.queries();
            controller.move_shape(dt, &qp, shape.as_ref(), &pose, to_r(desired), |_| {})
        };
        let applied = from_r(moved.translation);
        s.feet += applied;
        s.grounded = moved.grounded && vy <= 0.0;
        if vy > 0.0 && applied.y < desired.y * 0.5 {
            // Hit a ceiling.
            vy = 0.0;
        }
        if s.grounded {
            vy = 0.0;
        }
        // In the air, hitting something takes the speed away.
        let got = Vec3::new(applied.x, 0.0, applied.z) / dt;
        self.momentum = if s.grounded || got.length() >= horiz.length() * 0.999 {
            horiz
        } else {
            got
        };
        s.velocity = Vec3::new(got.x, vy, got.z);
        s.in_danger = self.overlaps(s.feet, height, 0.05, |co| co.user_data == DANGER);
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
}

//! The player's body: a jointed mannequin made from the level's player
//! sizes, and the movement that goes with what the player does. There is no
//! model file: the parts are turned shapes, and the poses are worked out
//! from the speed, so the feet stay where they touch the ground.
//!
//! In the mannequin's own space it faces -Z, +X is its right and +Y is up;
//! the origin is between its feet. Sizes are shares of its height.

use std::f32::consts::{PI, TAU};

use glam::{Mat4, Quat, Vec3, Vec4};

use crate::scene::{OPEN, Tris, Vertex, linear3};

/// What the mannequin follows, each frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct Motion {
    pub feet: Vec3,
    pub velocity: Vec3,
    pub grounded: bool,
    pub crouched: bool,
    pub flying: bool,
    /// Where the player looks: radians clockwise from north.
    pub yaw: f32,
    /// Radians, up is positive.
    pub pitch: f32,
}

// The joints, as shares of the height.
const ANKLE: f32 = 0.045;
const SHIN: f32 = 0.235;
const THIGH: f32 = 0.24;
const HIP_SIDE: f32 = 0.052;
/// From the hips' middle to the hip joints.
const HIP_DROP: f32 = 0.012;
const PELVIS: f32 = ANKLE + SHIN + THIGH + HIP_DROP - 0.004;
const WAIST: f32 = 0.079;
const CHEST: f32 = 0.218;
const SHOULDER_UP: f32 = 0.172;
const SHOULDER_SIDE: f32 = 0.106;
const UPPER_ARM: f32 = 0.158;
const FOREARM: f32 = 0.142;
const NECK: f32 = 0.036;

/// The state that carries over from frame to frame.
#[derive(Debug, Clone)]
pub struct Mannequin {
    height: f32,
    parts: Vec<Part>,
    /// Where in a stride it is, in turns: 0 to 1.
    phase: f32,
    /// Its own ground velocity, smoothed.
    velocity: Vec3,
    /// Where the hips face, and how fast they turn.
    body_yaw: f32,
    turning: f32,
    /// How much of each applies, 0 to 1.
    crouch: f32,
    air: f32,
    /// The knees giving way after a landing, 0 to 1.
    landing: f32,
    fall_speed: f32,
    /// The feet's height, smoothed over steps.
    base_y: f32,
    /// How far each foot's ground is above `base_y`.
    ground: [f32; 2],
    clock: f32,
    started: bool,
}

/// The joints a part can hang on.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Bone {
    Pelvis,
    Waist,
    Chest,
    Neck,
    Head,
    UpperArm(usize),
    Forearm(usize),
    Hand(usize),
    Thigh(usize),
    Shin(usize),
    Foot(usize),
}

/// One rigid part, in its bone's space, for a mannequin one metre tall.
#[derive(Debug, Clone)]
struct Part {
    bone: Bone,
    vertices: Vec<(Vec3, Vec3)>,
    indices: Vec<u32>,
    look: Look,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Look {
    Shell,
    Joint,
    Accent,
}

impl Look {
    /// The colour (sRGB) and the material: roughness, metalness, glow.
    fn surface(self) -> ([f32; 3], [f32; 3]) {
        match self {
            Look::Shell => ([0.80, 0.80, 0.79], [0.42, 0.0, 0.0]),
            Look::Joint => ([0.17, 0.18, 0.20], [0.38, 0.6, 0.0]),
            Look::Accent => ([0.95, 0.45, 0.12], [0.35, 0.0, 0.0]),
        }
    }
}

/// A cross-section of a part: how far along, half width, half depth, and
/// how far its middle is moved in depth.
type Ring = (f32, f32, f32, f32);

/// How many corners a cross-section has.
const SIDES: usize = 18;

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Moves `value` toward `to`; `rate` is how many times a second it would
/// get there at its first speed. The same at any frame rate.
fn follow(value: f32, to: f32, rate: f32, dt: f32) -> f32 {
    mix(value, to, 1.0 - (-rate * dt).exp())
}

/// An angle between -PI and PI.
fn wrap(a: f32) -> f32 {
    (a + PI).rem_euclid(TAU) - PI
}

fn turn(yaw: f32) -> Quat {
    Quat::from_rotation_y(-yaw)
}

/// A smooth skin through `rings`, in order along Y, with a round end of
/// `caps` length at each side.
fn skin(rings: &[Ring], caps: (f32, f32)) -> (Vec<(Vec3, Vec3)>, Vec<u32>) {
    let mut all: Vec<Ring> = Vec::new();
    // More rings between the given ones, on a curve, so they do not show.
    let at = |i: isize| rings[i.clamp(0, rings.len() as isize - 1) as usize];
    let curve = |a: f32, b: f32, c: f32, d: f32, t: f32| {
        0.5 * (2.0 * b
            + (c - a) * t
            + (2.0 * a - 5.0 * b + 4.0 * c - d) * t * t
            + (3.0 * b - a - 3.0 * c + d) * t * t * t)
    };
    for i in 0..rings.len() as isize - 1 {
        let (a, b, c, d) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        for step in 0..4 {
            let t = step as f32 / 4.0;
            all.push((
                mix(b.0, c.0, t),
                curve(a.1, b.1, c.1, d.1, t).max(0.001),
                curve(a.2, b.2, c.2, d.2, t).max(0.001),
                curve(a.3, b.3, c.3, d.3, t),
            ));
        }
    }
    all.push(at(rings.len() as isize - 1));
    let (first, last) = (all[0], all[all.len() - 1]);
    let way = (last.0 - first.0).signum();
    let round = |end: Ring, out: f32| {
        [0.35f32, 0.65, 0.88, 0.99].map(|k| {
            let w = (1.0 - k * k).sqrt();
            (end.0 + out * k, end.1 * w, end.2 * w, end.3)
        })
    };
    let mut start = round(first, -way * caps.0);
    start.reverse();
    let mut full: Vec<Ring> = start.to_vec();
    full.extend(all);
    full.extend(round(last, way * caps.1));

    let mut points: Vec<Vec3> = Vec::new();
    for (y, rx, rz, cz) in &full {
        for k in 0..SIDES {
            let a = k as f32 / SIDES as f32 * TAU;
            points.push(Vec3::new(rx * a.cos(), *y, cz + rz * a.sin()));
        }
    }
    let mut indices = Vec::new();
    let mut face = |a: usize, b: usize, c: usize| {
        // The outside faces away whichever way the rings run.
        let t = if way > 0.0 { [a, c, b] } else { [a, b, c] };
        indices.extend(t.map(|i| i as u32));
    };
    for r in 0..full.len() - 1 {
        for k in 0..SIDES {
            let n = (k + 1) % SIDES;
            let (a, b) = (r * SIDES + k, r * SIDES + n);
            let (c, d) = (a + SIDES, b + SIDES);
            face(a, b, c);
            face(b, d, c);
        }
    }
    let end = (full.len() - 1) * SIDES;
    for k in 1..SIDES - 1 {
        face(0, k + 1, k);
        face(end, end + k, end + k + 1);
    }
    let mut normals = vec![Vec3::ZERO; points.len()];
    for t in indices.as_chunks::<3>().0 {
        let [a, b, c] = [t[0], t[1], t[2]].map(|i| i as usize);
        let n = (points[b] - points[a]).cross(points[c] - points[a]);
        for i in [a, b, c] {
            normals[i] += n;
        }
    }
    let vertices = points
        .into_iter()
        .zip(normals)
        .map(|(p, n)| (p, n.normalize_or(Vec3::Y)))
        .collect();
    (vertices, indices)
}

fn parts() -> Vec<Part> {
    let mut out = Vec::new();
    let mut add = |bone, look, rings: &[Ring], caps, place: Mat4| {
        let (mut vertices, indices) = skin(rings, caps);
        for (p, n) in &mut vertices {
            *p = place.transform_point3(*p);
            *n = place.transform_vector3(*n).normalize_or(Vec3::Y);
        }
        out.push(Part {
            bone,
            vertices,
            indices,
            look,
        });
    };
    let here = Mat4::IDENTITY;
    let ball = |r: f32| [(-r * 0.02, r, r, 0.0), (r * 0.02, r, r, 0.0)];

    add(
        Bone::Pelvis,
        Look::Shell,
        &[
            (-0.052, 0.050, 0.047, 0.004),
            (-0.020, 0.086, 0.062, 0.004),
            (0.020, 0.083, 0.058, 0.0),
            (0.042, 0.072, 0.050, 0.0),
        ],
        (0.018, 0.012),
        here,
    );
    add(
        Bone::Waist,
        Look::Joint,
        &[
            (-0.045, 0.064, 0.045, 0.0),
            (0.010, 0.061, 0.043, -0.002),
            (0.060, 0.066, 0.047, -0.002),
        ],
        (0.01, 0.01),
        here,
    );
    // The chest, with a coloured collar that shows which way it faces.
    add(
        Bone::Chest,
        Look::Shell,
        &[
            (-0.018, 0.070, 0.050, -0.002),
            (0.040, 0.082, 0.062, -0.004),
            (0.100, 0.096, 0.070, -0.004),
            (0.150, 0.098, 0.062, 0.002),
            (0.185, 0.068, 0.046, 0.006),
        ],
        (0.015, 0.020),
        here,
    );
    add(
        Bone::Chest,
        Look::Accent,
        &[(-0.012, 0.030, 0.016, 0.0), (0.012, 0.034, 0.016, 0.0)],
        (0.012, 0.012),
        Mat4::from_translation(Vec3::new(0.0, 0.112, -0.062)),
    );
    add(
        Bone::Neck,
        Look::Joint,
        &[(-0.03, 0.034, 0.034, 0.004), (0.05, 0.028, 0.029, 0.0)],
        (0.005, 0.005),
        here,
    );
    add(
        Bone::Head,
        Look::Shell,
        &[
            (0.010, 0.026, 0.030, -0.012),
            (0.040, 0.040, 0.046, -0.006),
            (0.080, 0.045, 0.055, 0.0),
            (0.106, 0.040, 0.049, 0.002),
        ],
        (0.012, 0.026),
        here,
    );
    // A visor, for a face.
    add(
        Bone::Head,
        Look::Joint,
        &[(-0.010, 0.034, 0.020, 0.0), (0.010, 0.036, 0.020, 0.0)],
        (0.010, 0.012),
        Mat4::from_translation(Vec3::new(0.0, 0.074, -0.0385)),
    );
    for s in 0..2 {
        let side = [-1.0, 1.0][s];
        add(
            Bone::UpperArm(s),
            Look::Joint,
            &ball(0.034),
            (0.034, 0.034),
            here,
        );
        add(
            Bone::UpperArm(s),
            Look::Shell,
            &[
                (-0.012, 0.032, 0.033, 0.0),
                (-0.060, 0.029, 0.031, 0.0),
                (-0.128, 0.022, 0.023, 0.0),
            ],
            (0.022, 0.010),
            here,
        );
        add(
            Bone::Forearm(s),
            Look::Joint,
            &ball(0.0215),
            (0.0215, 0.0215),
            here,
        );
        add(
            Bone::Forearm(s),
            Look::Shell,
            &[
                (-0.018, 0.022, 0.023, 0.0),
                (-0.050, 0.024, 0.025, 0.0),
                (-0.122, 0.0155, 0.017, 0.0),
            ],
            (0.010, 0.008),
            here,
        );
        add(
            Bone::Hand(s),
            Look::Joint,
            &ball(0.0145),
            (0.0145, 0.0145),
            here,
        );
        // A mitten and a thumb.
        add(
            Bone::Hand(s),
            Look::Shell,
            &[
                (-0.012, 0.011, 0.018, 0.0),
                (-0.045, 0.012, 0.024, -0.002),
                (-0.082, 0.009, 0.018, -0.002),
            ],
            (0.006, 0.014),
            Mat4::from_rotation_x(0.18),
        );
        add(
            Bone::Hand(s),
            Look::Shell,
            &[(-0.012, 0.008, 0.008, 0.0), (-0.044, 0.007, 0.007, 0.0)],
            (0.006, 0.007),
            Mat4::from_translation(Vec3::new(-side * 0.004, -0.012, -0.014))
                * Mat4::from_rotation_x(0.75),
        );
        add(
            Bone::Thigh(s),
            Look::Joint,
            &ball(0.046),
            (0.046, 0.046),
            here,
        );
        add(
            Bone::Thigh(s),
            Look::Shell,
            &[
                (-0.022, 0.047, 0.050, 0.0),
                (-0.090, 0.045, 0.050, -0.003),
                (-0.200, 0.031, 0.034, -0.002),
            ],
            (0.022, 0.012),
            here,
        );
        add(
            Bone::Shin(s),
            Look::Joint,
            &ball(0.030),
            (0.030, 0.030),
            here,
        );
        add(
            Bone::Shin(s),
            Look::Shell,
            &[
                (-0.024, 0.030, 0.032, 0.0),
                (-0.075, 0.031, 0.036, 0.007),
                (-0.200, 0.019, 0.021, 0.002),
            ],
            (0.012, 0.010),
            here,
        );
        add(
            Bone::Foot(s),
            Look::Joint,
            &ball(0.021),
            (0.021, 0.021),
            here,
        );
        // The foot, heel to toe: turned so that it lies along -Z.
        add(
            Bone::Foot(s),
            Look::Shell,
            &[
                (-0.030, 0.021, 0.022, 0.0),
                (0.010, 0.024, 0.026, -0.003),
                (0.060, 0.028, 0.017, 0.006),
                (0.095, 0.024, 0.012, 0.010),
            ],
            (0.012, 0.016),
            Mat4::from_translation(Vec3::new(0.0, -0.022, 0.0)) * Mat4::from_rotation_x(-PI / 2.0),
        );
    }
    out
}

/// How a stride goes at a speed: strides a second, the share of a stride a
/// foot is on the ground, and how high it lifts.
struct Gait {
    rate: f32,
    contact: f32,
    lift: f32,
    /// How much of a contact is in front of the body. Runners land with the
    /// foot nearly under them.
    ahead: f32,
    /// 0 walking, 1 running.
    run: f32,
}

/// `speed` is in heights a second, so a small mannequin takes more steps.
fn gait(speed: f32) -> Gait {
    // People change from a walk to a run at about 2 m/s.
    let run = smooth((speed - 0.95) / 0.75);
    let fast = smooth((speed - 1.5) / 2.8);
    // As long as a leg can reach comfortably, and never slower than a
    // stroll.
    let contact = mix(0.62, mix(0.40, 0.27, fast), run);
    let reach = mix(0.30, mix(0.52, 0.64, fast), run) * smooth(speed / 0.5).max(0.35);
    Gait {
        rate: (speed * contact / reach).clamp(0.7, 2.4),
        contact,
        ahead: mix(0.5, 0.36, run),
        lift: mix(0.045, mix(0.13, 0.22, fast), run),
        run,
    }
}

/// Where a foot is in its stride: how far along the way it goes (in the
/// distance the body covers during a contact: from [`Gait::ahead`] to one
/// less), its lift, and its tilt (toe up is positive).
fn foot_path(phase: f32, g: &Gait) -> (f32, f32, f32) {
    let p = phase.rem_euclid(1.0);
    if p < g.contact {
        let t = p / g.contact;
        // On the ground it goes back as fast as the body goes forward, so
        // in the world it stands still.
        let heel_up = smooth((t - 0.6) / 0.4);
        let toe_up = mix(0.35, 0.10, g.run) * (1.0 - smooth(t / 0.22));
        (g.ahead - t, 0.030 * heel_up, toe_up - 0.7 * heel_up)
    } else {
        let t = (p - g.contact) / (1.0 - g.contact);
        let along = g.ahead - 1.0 + smooth(t);
        let up = (t * PI).sin().max(0.0).powf(0.8);
        let tilt = mix(-0.7, mix(0.35, 0.10, g.run), smooth(t));
        (along, g.lift * up + 0.030 * (1.0 - smooth(t * 3.0)), tilt)
    }
}

/// The turns of a two-part limb whose end is at `to`: the first part's and
/// the second part's, both hanging along -Y. `bend` is the way the middle
/// joint points.
fn reach(from: Vec3, to: Vec3, a: f32, b: f32, bend: Vec3) -> (Quat, Quat) {
    let d = to - from;
    let len = d.length().clamp((a - b).abs() + 1e-3, (a + b) * 0.9995);
    let dir = d.normalize_or(Vec3::NEG_Y);
    let side = (bend - dir * bend.dot(dir)).normalize_or(Vec3::NEG_Z);
    let along = (a * a - b * b + len * len) / (2.0 * len);
    let out = (a * a - along * along).max(0.0).sqrt();
    let middle = from + dir * along + side * out;
    let end = from + dir * len;
    // Both parts keep their front (-Z) toward the bend.
    let aim = |down: Vec3| {
        let y = -down.normalize_or(Vec3::NEG_Y);
        let z = -(side - y * side.dot(y)).normalize_or(Vec3::NEG_Z);
        Quat::from_mat3(&glam::Mat3::from_cols(y.cross(z), y, z)).normalize()
    };
    (aim(middle - from), aim(end - middle))
}

impl Mannequin {
    /// A mannequin `height` metres tall.
    pub fn new(height: f32) -> Self {
        Self {
            height: height.max(0.1),
            parts: parts(),
            phase: 0.0,
            velocity: Vec3::ZERO,
            body_yaw: 0.0,
            turning: 0.0,
            crouch: 0.0,
            air: 0.0,
            landing: 0.0,
            fall_speed: 0.0,
            base_y: 0.0,
            ground: [0.0; 2],
            clock: 0.0,
            started: false,
        }
    }

    /// Which way the hips go: the way of travel, or back to front when the
    /// player goes backward. The second value is 1 forward, -1 backward.
    fn heading(&self, m: &Motion) -> (f32, f32) {
        let v = self.velocity;
        if Vec3::new(v.x, 0.0, v.z).length() < 0.25 {
            return (m.yaw, 1.0);
        }
        let way = v.x.atan2(-v.z);
        if wrap(way - m.yaw).abs() > 1.75 {
            (way + PI, -1.0)
        } else {
            (way, 1.0)
        }
    }

    /// Moves on by `dt` seconds. `ground` gives the height of the ground
    /// under a point, if there is any near.
    pub fn update(&mut self, dt: f32, m: &Motion, ground: impl Fn(Vec3) -> Option<f32>) {
        let far = (m.feet.y - self.base_y).abs() > self.height;
        if !self.started || far {
            self.started = true;
            self.base_y = m.feet.y;
            self.body_yaw = m.yaw;
            self.fall_speed = 0.0;
        }
        let dt = dt.clamp(0.0, 0.1);
        let h = self.height;
        self.clock += dt;
        let flat = Vec3::new(m.velocity.x, 0.0, m.velocity.z);
        self.velocity = self.velocity.lerp(flat, 1.0 - (-14.0 * dt).exp());
        let speed = self.velocity.length();

        // The hips turn toward the way of travel; standing, they wait until
        // the head has turned far, then step round.
        let (to, _) = self.heading(m);
        let off = wrap(to - self.body_yaw);
        let standing = speed < 0.25;
        let step = if !standing {
            off * (1.0 - (-10.0 * dt).exp())
        } else if off.abs() > 0.8 || self.turning > 0.3 {
            (off.signum() * 5.0 * dt).clamp(-off.abs(), off.abs())
        } else {
            0.0
        };
        self.body_yaw = wrap(self.body_yaw + step);
        let steps = standing && off.abs() > 0.08 && step != 0.0;
        self.turning = follow(self.turning, f32::from(u8::from(steps)), 12.0, dt);

        let on_ground = m.grounded && !m.flying;
        if on_ground {
            if self.fall_speed > 2.0 {
                self.landing = (self.fall_speed / 11.0).min(1.0);
            }
            self.fall_speed = 0.0;
        } else {
            self.fall_speed = (-m.velocity.y).max(0.0);
        }
        self.landing = follow(self.landing, 0.0, 7.0, dt);
        self.air = follow(self.air, f32::from(u8::from(!on_ground)), 13.0, dt);
        self.crouch = follow(self.crouch, f32::from(u8::from(m.crouched)), 12.0, dt);

        // Up steps, the feet jump; the body glides.
        self.base_y = if on_ground {
            follow(self.base_y, m.feet.y, 16.0, dt).clamp(m.feet.y - 0.3 * h, m.feet.y + 0.3 * h)
        } else {
            m.feet.y
        };

        let g = gait(speed / h);
        if on_ground {
            let rate = if standing { 1.6 * self.turning } else { g.rate };
            self.phase = (self.phase + rate * dt).rem_euclid(1.0);
        }
        for foot in 0..2 {
            let at = self.foot_spot(foot, m);
            let at = m.feet + turn(self.body_yaw) * Vec3::new(at.x, 0.0, at.z) * h;
            let to = if on_ground {
                ground(at).map_or(0.0, |y| (y - self.base_y).clamp(-0.3 * h, 0.3 * h))
            } else {
                0.0
            };
            self.ground[foot] = follow(self.ground[foot], to, 22.0, dt);
        }
    }

    /// A foot's place on level ground, in the body's space, as shares of
    /// the height: x and z, its lift in y.
    fn foot_spot(&self, foot: usize, m: &Motion) -> Vec3 {
        let speed = self.velocity.length() / self.height;
        let (_, way) = self.heading(m);
        let g = gait(speed);
        let (along, lift, _) = foot_path(self.phase + 0.5 * foot as f32, &g);
        let moving = smooth(speed / 0.35);
        let side = [-1.0, 1.0][foot];
        // Feet land closer to the middle the faster it goes.
        let apart = mix(HIP_SIDE + 0.012, mix(0.045, 0.026, g.run), moving) + 0.03 * self.crouch;
        let travel = speed * g.contact / g.rate;
        let step = (self.phase + 0.5 * foot as f32).rem_euclid(1.0);
        let shuffle = 0.05 * self.turning * (step * TAU).sin().max(0.0);
        // Standing, one foot a little ahead looks at ease.
        let rest = -side * 0.022 * (1.0 - moving) * (1.0 - self.turning);
        Vec3::new(
            side * apart,
            lift * moving + shuffle,
            -(along * travel * way) * moving + rest,
        )
    }

    /// Every bone's place in the world.
    fn pose(&self, m: &Motion) -> impl Fn(Bone) -> Mat4 + use<> {
        let h = self.height;
        let speed = self.velocity.length() / h;
        let g = gait(speed);
        let moving = smooth(speed / 0.35);
        let (_, way) = self.heading(m);
        let (crouch, air) = (self.crouch, self.air);
        let ground = 1.0 - air;
        let wave = self.phase * TAU;
        let breath = (self.clock * 1.7).sin();

        // The hips: up and down twice a stride, lowest just after a foot
        // lands; lower to crouch and to take a landing.
        let bob = (2.0 * wave - TAU * g.contact).cos();
        let mut hips = Vec3::new(0.0, PELVIS, 0.0);
        // Low enough for the leg to reach where the foot lands.
        let landing = g.ahead * speed * g.contact / g.rate;
        let leg = 0.995 * (THIGH + SHIN);
        let low = ANKLE + HIP_DROP + (leg * leg - landing * landing).max(0.0).sqrt();
        hips.y = hips
            .y
            .min(mix(PELVIS - 0.001, low - 0.002, moving * ground));
        hips.y -= (bob + 1.0) * mix(0.004, 0.012, g.run) * moving * ground;
        hips.y += 0.0015 * breath * (1.0 - moving);
        hips.y = mix(hips.y, 0.290 + 0.2 * (hips.y - PELVIS), crouch);
        hips.y -= 0.13 * self.landing * ground;
        hips.x += (wave - PI * g.contact).cos() * -0.010 * moving * ground;
        // Never higher than the lower foot lets it.
        hips.y += self.ground[0].min(self.ground[1]).min(0.0) / h * 0.9;

        let lean = mix(0.02, mix(0.05, 0.20, g.run), moving) * way.max(0.0) * moving * ground
            + 1.06 * crouch
            + 0.35 * self.landing
            + 0.10 * air;
        let hip_turn = (wave - PI * g.contact).sin() * mix(0.09, 0.16, g.run) * moving * ground;
        let hip_roll = (wave - PI * g.contact).cos() * 0.045 * moving * ground;
        let pelvis_turn = Quat::from_rotation_y(hip_turn * way)
            * Quat::from_rotation_z(hip_roll)
            * Quat::from_rotation_x(-lean * 0.45);
        let pelvis = Mat4::from_rotation_translation(pelvis_turn, hips);

        // The trunk turns back toward where the player looks, and the head
        // the rest of the way.
        let look = wrap(m.yaw - self.body_yaw).clamp(-1.9, 1.9);
        let waist = pelvis
            * Mat4::from_rotation_translation(
                Quat::from_rotation_y(-look * 0.25 - hip_turn * way * 0.9)
                    * Quat::from_rotation_z(-hip_roll)
                    * Quat::from_rotation_x(-lean * 0.35),
                Vec3::Y * 0.030,
            );
        let chest = waist
            * Mat4::from_rotation_translation(
                Quat::from_rotation_y(-look * 0.25 - hip_turn * way * 0.9)
                    * Quat::from_rotation_x(-lean * 0.20 + 0.008 * breath),
                Vec3::Y * (WAIST - 0.030),
            );
        let nod = (m.pitch * 0.55).clamp(-0.6, 0.6);
        let neck = chest
            * Mat4::from_rotation_translation(
                Quat::from_rotation_y((-look * 0.22).clamp(-0.5, 0.5))
                    * Quat::from_rotation_x(lean * 0.45 + nod * 0.4),
                Vec3::Y * (CHEST - 0.005),
            );
        let head = neck
            * Mat4::from_rotation_translation(
                Quat::from_rotation_y((-look * 0.28).clamp(-0.7, 0.7))
                    * Quat::from_rotation_x(lean * 0.40 + nod * 0.6),
                Vec3::Y * NECK,
            );

        // In the air: one knee up while rising, both legs reaching down
        // while falling. Flying, they trail.
        let rising = smooth(m.velocity.y / (2.2 * h) * 0.5 + 0.5);
        let mut bones = vec![
            (Bone::Pelvis, pelvis),
            (Bone::Waist, waist),
            (Bone::Chest, chest),
            (Bone::Neck, neck),
            (Bone::Head, head),
        ];
        for s in 0..2 {
            let side = [-1.0, 1.0][s];
            let phase = self.phase + 0.5 * s as f32;
            let (_, _, tilt) = foot_path(phase, &g);
            let spot = self.foot_spot(s, m);
            let tilt = tilt * moving * way.max(0.35) * ground;
            // On its toes, the ankle rises over the toe.
            let mut ankle = spot + Vec3::Y * (ANKLE + self.ground[s] / h);
            let lead = [1.0, 0.0][s];
            let jump = Vec3::new(
                side * 0.055,
                hips.y - mix(0.43, mix(0.40, 0.27, lead), rising),
                mix(mix(0.05, -0.05, lead), mix(0.13, -0.13, lead), rising),
            );
            let float = Vec3::new(side * 0.045, hips.y - 0.45, 0.10 + 0.03 * lead);
            ankle = ankle.lerp(if m.flying { float } else { jump }, smooth(air));

            let hip = pelvis.transform_point3(Vec3::new(side * HIP_SIDE, -HIP_DROP, 0.0));
            let knee_way = Vec3::new(side * mix(0.10, 0.32, crouch), 0.0, -1.0);
            let (thigh, shin) = reach(hip, ankle, THIGH, SHIN, knee_way);
            let knee = hip + thigh * Vec3::NEG_Y * THIGH;
            let end = knee + shin * Vec3::NEG_Y * SHIN;
            let foot = Quat::from_rotation_y(-side * 0.10)
                * Quat::from_rotation_x(mix(tilt, -0.55, smooth(air)));
            bones.push((Bone::Thigh(s), Mat4::from_rotation_translation(thigh, hip)));
            bones.push((Bone::Shin(s), Mat4::from_rotation_translation(shin, knee)));
            bones.push((Bone::Foot(s), Mat4::from_rotation_translation(foot, end)));

            // Arms swing against the legs; elbows bend more when running.
            let swing = (wave + PI * s as f32 - PI * g.contact + 0.35).cos();
            // Less when the trunk is turned away from the hips.
            let amount = mix(0.38, 0.62, g.run) * moving * way * (1.0 - 0.25 * look.abs());
            let walk_arm = -swing * amount + mix(0.0, -0.12, g.run) * moving;
            let walk_elbow =
                mix(0.14, mix(0.34, 1.45, g.run), moving) - swing * mix(0.10, 0.28, g.run) * moving;
            let arm = mix(walk_arm, 0.55, crouch * (1.0 - 0.5 * moving));
            let elbow = mix(walk_elbow, 1.15, crouch);
            let up = mix(0.35, if rising > 0.5 { 0.75 } else { 0.35 }, lead);
            let arm = mix(arm, if m.flying { -0.45 } else { up }, air);
            let elbow = mix(elbow, if m.flying { 0.25 } else { 0.75 }, air);
            let out = mix(0.13 + 0.02 * breath * (1.0 - moving), 0.16, g.run * moving);
            let out = mix(out, if m.flying { 0.35 } else { 0.75 }, air) + 0.25 * self.landing;
            let shoulder = chest
                * Mat4::from_rotation_translation(
                    Quat::from_rotation_z(side * out) * Quat::from_rotation_x(arm),
                    Vec3::new(side * SHOULDER_SIDE, SHOULDER_UP, 0.0),
                );
            let forearm = shoulder
                * Mat4::from_rotation_translation(
                    Quat::from_rotation_y(side * mix(0.12, 0.26, g.run * moving))
                        * Quat::from_rotation_x(elbow),
                    Vec3::NEG_Y * UPPER_ARM,
                );
            let hand = forearm
                * Mat4::from_rotation_translation(
                    Quat::from_rotation_x(0.12),
                    Vec3::NEG_Y * FOREARM,
                );
            bones.push((Bone::UpperArm(s), shoulder));
            bones.push((Bone::Forearm(s), forearm));
            bones.push((Bone::Hand(s), hand));
        }

        let base = Vec3::new(m.feet.x, self.base_y, m.feet.z);
        let world =
            Mat4::from_scale_rotation_translation(Vec3::splat(h), turn(self.body_yaw), base);
        move |bone| {
            let local = bones.iter().find(|(b, _)| *b == bone).map(|(_, m)| *m);
            world * local.unwrap_or(Mat4::IDENTITY)
        }
    }

    /// The mannequin as triangles, in the world.
    pub fn tris(&self, m: &Motion) -> Tris {
        let pose = self.pose(m);
        let mut out = Tris::default();
        for part in &self.parts {
            let place = pose(part.bone);
            let base = out.vertices.len() as u32;
            let (color, material) = part.look.surface();
            let [r, g, b] = linear3(color);
            out.vertices.extend(part.vertices.iter().map(|(p, n)| {
                Vertex {
                    pos: place.transform_point3(*p).to_array(),
                    normal: (place * Vec4::from((*n, 0.0)))
                        .truncate()
                        .normalize_or(Vec3::Y)
                        .to_array(),
                    color: [r, g, b, 1.0],
                    grid: 0.0,
                    material,
                    uv: [0.0; 2],
                    light: OPEN,
                    spot: [-1.0; 2],
                }
            }));
            out.indices.extend(part.indices.iter().map(|i| base + i));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    /// Runs it for `seconds` and gives it and the last motion back.
    fn moving(velocity: Vec3, crouched: bool, seconds: f32) -> (Mannequin, Motion) {
        let mut body = Mannequin::new(1.8);
        let mut m = Motion {
            velocity,
            grounded: true,
            crouched,
            ..Default::default()
        };
        for _ in 0..(seconds / DT) as usize {
            m.feet += velocity * DT;
            body.update(DT, &m, |_| Some(0.0));
        }
        (body, m)
    }

    fn top_and_bottom(body: &Mannequin, m: &Motion) -> (f32, f32) {
        let tris = body.tris(m);
        let y = tris.vertices.iter().map(|v| v.pos[1]);
        (
            y.clone().fold(f32::MIN, f32::max),
            y.fold(f32::MAX, f32::min),
        )
    }

    #[test]
    fn it_is_as_tall_as_the_player_and_stands_on_the_ground() {
        let (body, m) = moving(Vec3::ZERO, false, 1.0);
        let (top, bottom) = top_and_bottom(&body, &m);
        assert!((top - 1.8).abs() < 0.04, "top {top}");
        assert!(bottom.abs() < 0.03, "bottom {bottom}");
    }

    #[test]
    fn crouched_it_fits_where_the_player_fits() {
        for speed in [0.0, 2.0] {
            let (mut body, mut m) = moving(Vec3::new(0.0, 0.0, -speed), true, 1.0);
            for _ in 0..60 {
                m.feet += m.velocity * DT;
                body.update(DT, &m, |_| Some(0.0));
                let (top, bottom) = top_and_bottom(&body, &m);
                // The player's shape is 0.6 of its height when crouched.
                assert!(top < 1.8 * 0.6 + 0.03, "top {top} at {speed} m/s");
                assert!(bottom > -0.06, "bottom {bottom} at {speed} m/s");
            }
        }
    }

    #[test]
    fn a_foot_on_the_ground_stays_where_it_is() {
        for speed in [1.4, 2.5, 4.5, 7.0] {
            let v = Vec3::new(speed * 0.6, 0.0, -speed * 0.8);
            let (mut body, mut m) = moving(v, false, 2.0);
            let g = gait(speed / 1.8);
            let mut before: Option<Vec3> = None;
            let mut seen = 0;
            for _ in 0..180 {
                m.feet += v * DT;
                body.update(DT, &m, |_| Some(0.0));
                // From the landing until the heel comes up.
                let on_ground = (0.02..0.55).contains(&(body.phase / g.contact));
                let at = body.pose(&m)(Bone::Foot(0)).w_axis.truncate();
                if on_ground && let Some(b) = before {
                    let slid = (at - b).length();
                    // The body covers 2 to 12 cm in this time.
                    assert!(slid < 0.25 * speed * DT, "slid {slid} m at {speed} m/s");
                    seen += 1;
                }
                before = on_ground.then_some(at);
            }
            assert!(seen > 10, "{seen} frames on the ground at {speed} m/s");
        }
    }

    #[test]
    fn the_hips_turn_to_the_way_it_goes_but_not_when_backing_up() {
        let hips = |v| wrap(moving(v, false, 1.0).0.body_yaw);
        assert!(hips(Vec3::new(0.0, 0.0, -3.0)).abs() < 0.01);
        assert!((hips(Vec3::new(3.0, 0.0, 0.0)) - PI / 2.0).abs() < 0.05);
        assert!(hips(Vec3::new(0.0, 0.0, 3.0)).abs() < 0.05, "backward");
    }

    #[test]
    fn each_foot_finds_its_own_step() {
        let mut body = Mannequin::new(1.8);
        let m = Motion {
            grounded: true,
            ..Default::default()
        };
        for _ in 0..90 {
            body.update(DT, &m, |p| Some(if p.x > 0.0 { 0.2 } else { 0.0 }));
        }
        let pose = body.pose(&m);
        let foot = |s| pose(Bone::Foot(s)).w_axis.y;
        assert!((foot(1) - foot(0) - 0.2).abs() < 0.02);
    }

    #[test]
    fn the_skins_face_outward() {
        for part in parts() {
            // The volume a closed skin holds is positive when it faces out.
            let volume: f32 = part
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| {
                    let [a, b, c] = t.map(|i| part.vertices[i as usize].0);
                    a.dot(b.cross(c)) / 6.0
                })
                .sum();
            assert!(volume > 0.0, "{:?} {:?}", part.bone, part.look);
        }
    }
}

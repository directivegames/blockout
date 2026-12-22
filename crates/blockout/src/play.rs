//! Play mode: walk the level as the player, with the same physics as the
//! headless player. The mouse looks around; the keys move.

use blockout_core::level::{Level, MarkerType, Piece};
use blockout_render::{Camera, Line};
use blockout_sim::{MoveInput, PlayerState, Sim};
use glam::Vec3;

/// The keys and mouse for one frame.
#[derive(Debug, Default, Clone, Copy)]
pub struct Keys {
    pub forward: f32,
    pub right: f32,
    pub up: f32,
    pub run: bool,
    pub jump: bool,
    pub crouch: bool,
    /// Mouse movement in pixels since the last frame.
    pub look: (f32, f32),
}

pub struct Play {
    pub sim: Sim,
    pub yaw: f32,
    pub pitch: f32,
    pub fly: bool,
    pub third_person: bool,
    /// Seconds since the run began.
    pub time: f32,
    /// When the player reached a goal, if they did.
    pub finished: Option<f32>,
    pub trail: Vec<Vec3>,
    trail_clock: f32,
    /// Where to come back to after dying or falling.
    respawn: (Vec3, f32),
    pub deaths: u32,
    /// Checkpoints touched, by name.
    pub checkpoints: Vec<String>,
    /// A message shown for a few seconds, and when it was set.
    pub message: Option<(String, f32)>,
    pub goals: Vec<(String, Vec3)>,
    checkpoint_spots: Vec<(String, Vec3, f32)>,
}

const SENSITIVITY: f32 = 0.0022;

impl Play {
    /// Starts at `feet`, facing `yaw` (radians clockwise from north).
    pub fn new(level: &Level, feet: Vec3, yaw: f32) -> Self {
        let mut sim = Sim::new(level);
        sim.spawn(feet);
        let marker_spots = |t: MarkerType| {
            level.pieces.iter().filter_map(move |p| match p {
                Piece::Marker(m) if m.marker == t => Some(m),
                _ => None,
            })
        };
        Self {
            sim,
            yaw,
            pitch: 0.0,
            fly: false,
            third_person: false,
            time: 0.0,
            finished: None,
            trail: vec![feet],
            trail_clock: 0.0,
            respawn: (feet, yaw),
            deaths: 0,
            checkpoints: Vec::new(),
            message: Some(("Esc: back to editing".into(), 0.0)),
            goals: marker_spots(MarkerType::Goal)
                .map(|m| (m.name.clone(), Vec3::new(m.x, m.y, m.z)))
                .collect(),
            checkpoint_spots: marker_spots(MarkerType::Checkpoint)
                .map(|m| {
                    (
                        m.name.clone(),
                        Vec3::new(m.x, m.y, m.z),
                        m.facing.to_radians(),
                    )
                })
                .collect(),
        }
    }

    pub fn state(&self) -> &PlayerState {
        self.sim.state()
    }

    fn say(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), self.time));
    }

    pub fn update(&mut self, dt: f32, keys: Keys) {
        let dt = dt.min(0.1);
        self.yaw += keys.look.0 * SENSITIVITY;
        self.pitch = (self.pitch - keys.look.1 * SENSITIVITY).clamp(-1.5, 1.5);
        let input = MoveInput {
            forward: keys.forward,
            right: keys.right,
            run: keys.run,
            jump: keys.jump,
            crouch: keys.crouch,
            fly: self.fly,
            up: keys.up,
            yaw: self.yaw,
            pitch: self.pitch,
        };
        let state = *self.sim.step(dt, &input);
        if self.finished.is_none() {
            self.time += dt;
        }

        // A trail point every tenth of a second.
        self.trail_clock += dt;
        if self.trail_clock >= 0.1 {
            self.trail_clock = 0.0;
            if self
                .trail
                .last()
                .is_none_or(|p| p.distance(state.feet) > 0.05)
            {
                self.trail.push(state.feet);
            }
        }

        let near = |p: Vec3| {
            let d = p - state.feet;
            Vec3::new(d.x, 0.0, d.z).length() < 1.0 && d.y.abs() < 1.5
        };
        for (name, p, yaw) in self.checkpoint_spots.clone() {
            if near(p) && !self.checkpoints.contains(&name) {
                self.checkpoints.push(name.clone());
                self.respawn = (p, yaw);
                self.say(format!("Checkpoint {name}"));
            }
        }
        if self.finished.is_none()
            && let Some((name, _)) = self.goals.iter().find(|(_, p)| near(*p)).cloned()
        {
            self.finished = Some(self.time);
            self.say(format!("Reached {name} in {:.1} s", self.time));
        }
        if !self.fly && (state.in_danger || state.fell) {
            self.deaths += 1;
            let why = if state.fell {
                "Fell out of the level"
            } else {
                "Touched danger"
            };
            self.say(format!("{why}: back to the last checkpoint"));
            let (p, yaw) = self.respawn;
            self.sim.spawn(p);
            self.yaw = yaw;
            self.pitch = 0.0;
        }
    }

    pub fn camera(&self, level: &Level) -> Camera {
        let s = self.sim.drawn();
        let eye = s.eye(&level.player);
        let mut cam = Camera {
            eye,
            yaw: self.yaw,
            pitch: self.pitch,
            fov_y: 75f32.to_radians(),
            ortho: None,
        };
        if self.third_person {
            let back = -cam.forward();
            let want = 4.0;
            let dist = self
                .sim
                .raycast(eye, back, want)
                .map_or(want, |(t, _)| (t - 0.3).max(0.3));
            cam.eye = eye + back * dist + Vec3::Y * 0.4;
        }
        cam
    }

    /// Lines that draw the player's body, for the third-person view.
    pub fn body_lines(&self, level: &Level) -> Vec<Line> {
        if !self.third_person {
            return Vec::new();
        }
        let s = self.sim.drawn();
        let p = &level.player;
        let h = if s.crouched { p.height * 0.6 } else { p.height };
        let r = p.radius;
        let color = [1.0, 0.35, 0.1, 1.0];
        let mut out = Vec::new();
        let n = 10;
        for ring in [0.0, h * 0.5, h] {
            for i in 0..n {
                let a0 = i as f32 / n as f32 * std::f32::consts::TAU;
                let a1 = (i + 1) as f32 / n as f32 * std::f32::consts::TAU;
                let q = |a: f32| s.feet + Vec3::new(a.cos() * r, ring, a.sin() * r);
                out.push(Line {
                    a: q(a0),
                    b: q(a1),
                    color,
                    width: 0.0,
                });
            }
        }
        for i in 0..4 {
            let a = i as f32 / 4.0 * std::f32::consts::TAU;
            let o = Vec3::new(a.cos() * r, 0.0, a.sin() * r);
            out.push(Line {
                a: s.feet + o,
                b: s.feet + o + Vec3::Y * h,
                color,
                width: 0.0,
            });
        }
        let f = blockout_sim::forward_dir(self.yaw);
        let head = s.feet + Vec3::Y * (h * 0.9);
        out.push(Line {
            a: head,
            b: head + f * 0.6,
            color,
            width: 0.0,
        });
        out
    }

    /// The name of the room the player is in, if any.
    pub fn room<'a>(&self, level: &'a Level) -> Option<&'a str> {
        let f = self.state().feet;
        level.pieces.iter().find_map(|p| match p {
            Piece::Room(r)
                if (f.x - r.x).abs() <= r.w / 2.0
                    && (f.z - r.z).abs() <= r.d / 2.0
                    && f.y >= r.y - 0.5
                    && f.y <= r.y + r.h =>
            {
                Some(r.name.as_str())
            }
            _ => None,
        })
    }

    pub fn toggle_fly(&mut self) {
        self.fly = !self.fly;
        let text = if self.fly {
            "Flying (F to land)"
        } else {
            "Walking"
        };
        self.say(text);
    }

    pub fn toggle_view(&mut self) {
        self.third_person = !self.third_person;
    }
}

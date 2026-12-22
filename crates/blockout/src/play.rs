//! Play mode: walk the level as the player, with the same physics as the
//! headless player. The mouse looks around; the keys move.

use blockout_core::level::{Level, MarkerType, Piece};
use blockout_render::Camera;
use blockout_render::mannequin::{Mannequin, Motion};
use blockout_render::scene::Tris;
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
    body: Mannequin,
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
    /// Where the player can appear again, in turn.
    spawns: Vec<(Vec3, f32)>,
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
            body: Mannequin::new(level.player.height),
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
            message: Some(("Esc: free the mouse   ·   Ctrl+P: stop playing".into(), 0.0)),
            spawns: marker_spots(MarkerType::Spawn)
                .map(|m| (Vec3::new(m.x, m.y, m.z), m.facing.to_radians()))
                .collect(),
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
        if let Some(yaw) = self.sim.take_turn() {
            self.yaw = yaw;
        }
        let up = self.sim.level_player().height * 0.4;
        let motion = self.motion();
        self.body.update(dt, &motion, |at| {
            let hit = self.sim.raycast(at + Vec3::Y * up, Vec3::NEG_Y, up * 2.0);
            hit.map(|(_, p)| p.y)
        });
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
            // A level with several places to appear uses them in turn.
            let (p, yaw) = if self.checkpoints.is_empty() && !self.spawns.is_empty() {
                self.say(why);
                self.spawns[self.deaths as usize % self.spawns.len()]
            } else {
                self.say(format!("{why}: back to the last checkpoint"));
                self.respawn
            };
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

    /// How the player moves, for its body.
    fn motion(&self) -> Motion {
        let s = self.sim.drawn();
        Motion {
            feet: s.feet,
            velocity: s.velocity,
            grounded: s.grounded,
            crouched: s.crouched,
            flying: self.fly,
            yaw: self.yaw,
            pitch: self.pitch,
        }
    }

    /// The lifts and the player's body, and how many of the indices show.
    /// Only the body's shadow does from its own eyes, or with a wall pushing
    /// the camera into it.
    pub fn figure(&self, camera: &Camera) -> (Tris, u32) {
        let s = self.sim.drawn();
        let chest = s.feet + Vec3::Y * self.sim.level_player().height * 0.7;
        let hidden = !self.third_person || camera.eye.distance(chest) < 0.9;
        let mut tris = Tris::default();
        for b in self.sim.lifts() {
            tris.add_lift(&b);
        }
        let lifts = tris.indices.len() as u32;
        tris.append(self.body.tris(&self.motion()));
        let seen = if hidden {
            lifts
        } else {
            tris.indices.len() as u32
        };
        (tris, seen)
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

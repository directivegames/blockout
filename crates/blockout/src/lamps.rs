//! The light of a level's lamps in play mode. It takes a moment to work out,
//! so that happens beside the window, once for each state of the level.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use blockout_core::geom::Built;
use blockout_core::level::{Level, Piece};
use blockout_core::light::gives_light;
use blockout_core::material::{Material, Pictures};
use blockout_render::{Lit, light_level};
use glam::{Vec3, Vec4};

/// What the light depends on.
#[derive(Clone, PartialEq)]
struct Of {
    pieces: Vec<Piece>,
    materials: Vec<Material>,
    /// With the pictures of the materials, or in plain colours.
    pictures: bool,
}

impl Of {
    fn new(level: &Level, pictures: bool) -> Self {
        let shapes = |p: &&Piece| !matches!(p, Piece::Note(_) | Piece::Marker(_));
        Self {
            pieces: level.pieces.iter().filter(shapes).cloned().collect(),
            materials: level.materials.clone(),
            pictures,
        }
    }
}

#[derive(Default)]
pub struct Lamps {
    /// The last two, for turning the materials off and on.
    kept: Vec<(Of, Arc<Lit>)>,
    job: Option<(Of, Receiver<Lit>)>,
    /// One that went wrong is not tried again.
    failed: Option<Of>,
    /// Where the light on the player was looked up last, and what it was.
    player: Option<(Vec3, Vec4)>,
}

impl Lamps {
    /// The light for `level`, if it has any and it is ready. Starts to work
    /// it out if not.
    pub fn get(
        &mut self,
        level: &Level,
        built: &Built,
        pictures: Option<&Pictures>,
    ) -> Option<Arc<Lit>> {
        if !gives_light(level) {
            self.job = None;
            return None;
        }
        let of = Of::new(level, pictures.is_some());
        if let Some((_, lit)) = self.kept.iter().find(|(o, _)| *o == of) {
            return Some(lit.clone());
        }
        let busy = self.job.as_ref().is_some_and(|(o, _)| *o == of);
        if !busy && self.failed.as_ref() != Some(&of) {
            let (done, when_done) = channel();
            let (level, built) = (level.clone(), built.clone());
            let pictures = pictures.cloned();
            std::thread::spawn(move || {
                let _ = done.send(light_level(&level, &built, pictures.as_ref()));
            });
            self.job = Some((of, when_done));
        }
        None
    }

    pub fn working(&self) -> bool {
        self.job.is_some()
    }

    /// Whether new light has become ready.
    pub fn poll(&mut self) -> bool {
        let Some((_, job)) = &self.job else {
            return false;
        };
        let got = job.try_recv();
        if matches!(got, Err(TryRecvError::Empty)) {
            return false;
        }
        self.take(got.ok())
    }

    /// Waits for it, for pictures and tests.
    pub fn finish(&mut self) -> bool {
        let Some((_, job)) = &self.job else {
            return false;
        };
        let got = job.recv();
        self.take(got.ok())
    }

    fn take(&mut self, got: Option<Lit>) -> bool {
        let Some((of, _)) = self.job.take() else {
            return false;
        };
        let Some(lit) = got else {
            self.failed = Some(of);
            return false;
        };
        self.kept.truncate(1);
        self.kept.insert(0, (of, Arc::new(lit)));
        self.player = None;
        true
    }

    /// The light on the player, who is at `p`. It follows gently.
    pub fn on_player(&mut self, lit: &Lit, p: Vec3) -> [f32; 4] {
        let light = match self.player {
            Some((at, light)) if at == p => light,
            Some((at, light)) if at.distance(p) < 2.0 => {
                light.lerp(Vec4::from(lit.lights.at(p)), 0.2)
            }
            _ => Vec4::from(lit.lights.at(p)),
        };
        self.player = Some((p, light));
        light.to_array()
    }
}

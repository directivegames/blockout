//! One frame of the app: the panels (egui), then the 3D view (the level
//! renderer) under them. Used by the window and by `--screenshot`, which
//! draws into an image instead.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use blockout_core::quake;
use blockout_core::settings::Settings;
use blockout_render::{Backdrop, Line, Lit, Renderer, SceneInput, report_lines};
use dg_ui::egui_theme::{Appearance, Themes};
use dg_ui::egui_theme_button::ThemeButton;
use glam::Vec3;

use crate::editor::Editor;
use crate::lamps::Lamps;
use crate::perf::Perf;
use crate::play::Play;
use crate::tree::Tree;
use crate::ui::{self, Action, Pick, Session};

pub struct Frame {
    pub ctx: egui::Context,
    egui_renderer: egui_wgpu::Renderer,
    renderer: Renderer,
    pub s: Session,
    /// Where the 3D view was drawn last, in points.
    pub view3d: Option<egui::Rect>,
    /// What the 3D scene was last built from.
    built_for: Option<(u64, bool, bool, bool, bool, Backdrop)>,
    lamps: Lamps,
    /// The light in the 3D view now.
    pub lit: Option<Arc<Lit>>,
    started: Instant,
}

pub struct FrameOut {
    pub platform: egui::PlatformOutput,
    /// Actions the window must carry out (files, quitting).
    pub actions: Vec<Action>,
    /// Whether the title bar should be light or dark, when that changed.
    pub window_theme: Option<egui::SystemTheme>,
}

const TRAIL_COLOR: [f32; 4] = [0.85, 0.1, 0.75, 1.0];

/// The colour of a line from checks that are out of date.
fn faded([r, g, b, a]: [f32; 4]) -> [f32; 4] {
    let mix = |v: f32| v * 0.3 + 0.6 * 0.7;
    [mix(r), mix(g), mix(b), a]
}

impl Frame {
    /// `theme_file` holds the user's choice of theme. Without one the frame
    /// starts in the light theme and keeps nothing, for tests and images.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        ed: Editor,
        theme_file: Option<PathBuf>,
    ) -> Self {
        let ctx = egui::Context::default();
        crate::style::apply(&ctx);
        let themes = match theme_file {
            Some(file) => ThemeButton::new(file, || None, &ctx),
            None => {
                let light = Themes {
                    appearance: Appearance::Light,
                    ..Default::default()
                };
                ThemeButton::with_store(light, |_| Ok(()), &ctx)
            }
        };
        Self {
            ctx,
            egui_renderer: egui_wgpu::Renderer::new(
                device,
                format,
                egui_wgpu::RendererOptions {
                    msaa_samples: 1,
                    depth_stencil_format: None,
                    dithering: true,
                    predictable_texture_filtering: false,
                },
            ),
            renderer: Renderer::new(device, queue, format),
            s: Session {
                ed,
                play: None,
                look: (0.0, 0.0),
                mouse_free: false,
                lighting: false,
                help: false,
                ask: None,
                pick: None,
                themes: themes.in_status_bar(),
                updates: None,
                settings: Settings::default(),
                settings_file: None,
                perf: Perf::default(),
                menu_keys: Default::default(),
                tree: Tree::default(),
            },
            view3d: None,
            built_for: None,
            lamps: Lamps::default(),
            lit: None,
            started: Instant::now(),
        }
    }

    pub fn start_play(&mut self, from_camera: bool) {
        let ed = &mut self.s.ed;
        let start = ed
            .level
            .start()
            .map(|m| (Vec3::new(m.x, m.y, m.z), m.facing.to_radians()));
        let (feet, yaw) = match (from_camera, start) {
            (false, Some(s)) => s,
            (false, None) => {
                ed.say("The level has no start marker, so play starts where the 3D view looks.");
                self.camera_spot()
            }
            (true, _) => self.camera_spot(),
        };
        let ed = &mut self.s.ed;
        ed.seal();
        self.s.play = Some(Play::new(&ed.level, feet, yaw));
        self.s.look = (0.0, 0.0);
        self.s.mouse_free = false;
    }

    /// The floor under the middle of the 3D view, and the view's heading.
    fn camera_spot(&self) -> (Vec3, f32) {
        let ed = &self.s.ed;
        let t = ed.orbit.target;
        let y = ed.floor_at(t.x, t.z, ed.orbit.eye().y.max(t.y + 2.0));
        (Vec3::new(t.x, y + 0.05, t.z), ed.orbit.yaw)
    }

    /// Opens a level file, or imports one of another game. With several
    /// levels in it, the user picks one.
    pub fn open_path(&mut self, path: PathBuf) {
        if !quake::reads(&path) {
            match Editor::open(&path) {
                Ok(ed) => self.show(ed, format!("Opened {}", path.display())),
                Err(e) => self.could_not_open(&path, &e),
            }
            return;
        }
        match quake::levels_in(&path) {
            Ok(names) if names.len() > 1 => {
                self.stop_play();
                self.s.pick = Some(Pick { path, names });
            }
            Ok(_) => self.import(&path, None),
            Err(e) => self.could_not_open(&path, &e),
        }
    }

    fn import(&mut self, path: &Path, name: Option<&str>) {
        match quake::import(path, name) {
            Ok(got) => {
                let n = got.level.pieces.len();
                let mut text = format!("Imported {n} pieces.");
                for note in got.notes {
                    text += " ";
                    text += &note;
                }
                let mut ed = Editor::unsaved(got.level);
                // They cover the walls they lie on.
                ed.hide_blockers = true;
                ed.pictures.kept = got.pictures;
                self.show(ed, text);
            }
            Err(e) => self.could_not_open(path, &e),
        }
    }

    fn show(&mut self, ed: Editor, text: String) {
        self.stop_play();
        self.s.ed = ed;
        self.s.ed.say(text);
    }

    fn could_not_open(&mut self, path: &Path, e: &anyhow::Error) {
        let text = format!("Could not open {}: {e:#}", path.display());
        self.s.ed.say(text);
    }

    /// Waits for the light of the lamps, for pictures and tests.
    pub fn finish_light(&mut self) {
        if self.lamps.finish() {
            self.built_for = None;
        }
    }

    pub fn stop_play(&mut self) {
        if let Some(play) = self.s.play.take() {
            let ed = &mut self.s.ed;
            ed.trails.push(play.trail.clone());
            if ed.trails.len() > 3 {
                ed.trails.remove(0);
            }
            let text = match play.finished {
                Some(t) => {
                    format!("Reached the goal in {t:.1} s. The run's path is drawn in magenta.")
                }
                None => format!(
                    "Played {:.1} s. The run's path is drawn in magenta.",
                    play.time
                ),
            };
            ed.say(text);
            ed.scene_version += 1;
        }
    }

    /// Runs the UI and draws everything into `target` (`size` pixels).
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        size: (u32, u32),
        mut raw: egui::RawInput,
    ) -> FrameOut {
        self.s.perf.begin(Instant::now());
        if self.s.play.is_none() {
            self.s.ed.poll_file();
        }
        self.s.ed.poll_checks();
        if raw.time.is_none() {
            raw.time = Some(self.started.elapsed().as_secs_f64());
        }
        let ctx = self.ctx.clone();
        let mut out = ui::Out {
            actions: Vec::new(),
            view3d: None,
        };
        let mut full = ctx.run_ui(raw, |ui| {
            out = ui::draw(ui, &mut self.s);
        });
        self.view3d = out.view3d;
        let mut actions = Vec::new();
        for a in out.actions {
            match a {
                Action::PlayFromStart => self.start_play(false),
                Action::PlayFromCamera => self.start_play(true),
                Action::StopPlay => self.stop_play(),
                Action::Pick(i) => {
                    if let Some(pick) = self.s.pick.take()
                        && let Some(name) = pick.names.get(i)
                    {
                        self.import(&pick.path, Some(name));
                    }
                }
                other => actions.push(other),
            }
        }

        // The 3D scene, rebuilt when what it shows has changed.
        let playing = self.s.play.is_some();
        let realistic = playing && self.s.settings.realistic;
        let look = crate::style::look(&ctx);
        let rgb = |c: egui::Color32| [c.r(), c.g(), c.b()].map(|v| f32::from(v) / 255.0);
        let backdrop = Backdrop {
            sky: rgb(look.sky),
            ground: rgb(look.ground),
        };
        let materials = self.s.settings.materials;
        let version = self.s.ed.scene_version;
        let trails = self.s.settings.show_trails;
        let key = (version, playing, realistic, materials, trails, backdrop);
        if self.lamps.poll() {
            self.built_for = None;
        }
        if self.built_for != Some(key) {
            self.built_for = Some(key);
            let ed = &self.s.ed;
            let mut lines: Vec<Line> = Vec::new();
            if !playing {
                let mut report = report_lines(&ed.report);
                if ed.checks_old {
                    for l in &mut report {
                        l.color = faded(l.color);
                    }
                }
                lines.extend(report);
            }
            for trail in ed.trails.iter().filter(|_| trails) {
                for w in trail.windows(2) {
                    lines.push(Line {
                        a: w[0] + Vec3::Y * 0.12,
                        b: w[1] + Vec3::Y * 0.12,
                        color: TRAIL_COLOR,
                        width: 0.12,
                    });
                }
            }
            let selected = if playing {
                Vec::new()
            } else {
                ed.selected_indices()
            };
            // Old reach colours would lie on floors that have moved away.
            let cells = (ed.show_reach && !playing && !ed.checks_old)
                .then_some((ed.report.cells.as_slice(), ed.report.cell));
            let pictures = materials.then_some(&ed.pictures);
            self.lit = match realistic {
                true => self.lamps.get(&ed.level, &ed.built, pictures),
                false => None,
            };
            self.renderer.set_scene(
                device,
                queue,
                &SceneInput {
                    level: &ed.level,
                    built: &ed.built,
                    selected: &selected,
                    hide_ceilings: ed.hide_ceilings && !playing,
                    hide_blockers: ed.hide_blockers,
                    lines: &lines,
                    cells,
                    show_markers: !playing,
                    backdrop,
                    realistic,
                    hide_lifts: playing,
                    pictures,
                    light: self.lit.as_ref().map(|l| &l.baked),
                },
            );
        }

        let ppp = full.pixels_per_point;
        let camera = match &self.s.play {
            Some(p) => p.camera(&self.s.ed.level),
            None => crate::view3d::camera(&self.s.ed.orbit),
        };
        let mut figure = self.s.play.as_ref().map(|p| p.figure(&camera));
        self.s.lighting = realistic && self.lamps.working();
        if let (Some((tris, _)), Some(lit), Some(p)) = (&mut figure, &self.lit, &self.s.play) {
            let middle = p.state().feet + Vec3::Y * self.s.ed.level.player.height / 2.0;
            tris.light(self.lamps.on_player(lit, middle));
        }
        self.renderer.set_figure(
            device,
            queue,
            figure.as_ref().map(|(tris, seen)| (tris, *seen)),
        );
        let viewport = match out.view3d {
            Some(r) => [
                r.min.x * ppp,
                r.min.y * ppp,
                r.width() * ppp,
                r.height() * ppp,
            ],
            None => [0.0, 0.0, 1.0, 1.0],
        };

        let paint_jobs = ctx.tessellate(full.shapes, ppp);
        for (id, deltas) in &full.textures_delta.set {
            for delta in deltas {
                self.egui_renderer.update_texture(device, queue, *id, delta);
            }
        }
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [size.0, size.1],
            pixels_per_point: ppp,
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("frame"),
        });
        self.renderer
            .render(device, queue, &mut encoder, target, size, viewport, &camera);
        let extra =
            self.egui_renderer
                .update_buffers(device, queue, &mut encoder, &paint_jobs, &screen);
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("egui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            self.egui_renderer
                .render(&mut pass.forget_lifetime(), &paint_jobs, &screen);
        }
        queue.submit(extra.into_iter().chain(std::iter::once(encoder.finish())));
        for id in &full.textures_delta.free {
            self.egui_renderer.free_texture(id);
        }
        // Every delta has been applied above.
        full.textures_delta.clear();
        let window_theme = full
            .viewport_output
            .values()
            .flat_map(|viewport| &viewport.commands)
            .filter_map(|command| match command {
                egui::ViewportCommand::SetTheme(theme) => Some(*theme),
                _ => None,
            })
            .next_back();
        self.s.perf.end(Instant::now());
        FrameOut {
            window_theme,
            platform: full.platform_output,
            actions,
        }
    }
}

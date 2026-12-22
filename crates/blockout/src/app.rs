//! The window: winit events, the GPU surface, file dialogs, and the mouse
//! lock while playing.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use blockout_core::quake;
use blockout_core::settings::Settings;
use blockout_render::gpu::{self, Gpu};
use dg_ui::egui_update::UpdateStatus;
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{CursorGrabMode, Theme, Window, WindowId};

use crate::editor::Editor;
use crate::frame::Frame;
use crate::ui::{Action, Answer, Ask, Then};

struct State {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    gpu: Gpu,
    egui_state: egui_winit::State,
    frame: Frame,
    locked: bool,
    title: String,
    dialog: Option<Dialog>,
    /// The title bar's theme when the user picked one; `None` is the
    /// system's.
    title_bar: Option<Theme>,
}

/// An open file dialog. It runs beside the window, which keeps drawing.
struct Dialog {
    picked: Pin<Box<dyn Future<Output = Option<rfd::FileHandle>>>>,
    goal: Goal,
}

/// What the picked file is for.
enum Goal {
    Open,
    /// Save the level there, then go on with this.
    SaveAs(Option<Then>),
    Export,
}

struct App {
    open: Option<PathBuf>,
    state: Option<State>,
    error: Option<String>,
}

pub fn run(open: Option<PathBuf>) -> anyhow::Result<()> {
    let event_loop = EventLoop::new()?;
    let mut app = App {
        open,
        state: None,
        error: None,
    };
    event_loop.run_app(&mut app)?;
    match app.error {
        Some(e) => anyhow::bail!(e),
        None => Ok(()),
    }
}

fn icon() -> Option<winit::window::Icon> {
    let img = image::load_from_memory(include_bytes!("../resources/icon.png"))
        .ok()?
        .into_rgba8();
    let (w, h) = img.dimensions();
    winit::window::Icon::from_rgba(img.into_raw(), w, h).ok()
}

impl App {
    fn create(&mut self, event_loop: &ActiveEventLoop) -> Result<State, String> {
        let ed = match &self.open {
            // Quake files open once there is a window, which may have to ask
            // for the level.
            Some(path) if quake::reads(path) => Editor::new(Editor::starter(), None),
            Some(path) if path.exists() => Editor::open(path).map_err(|e| format!("{e:#}"))?,
            Some(path) => {
                // A new file at that path.
                let mut ed = Editor::new(Editor::starter(), Some(path.clone()));
                ed.save().map_err(|e| format!("{e:#}"))?;
                ed
            }
            None => Editor::new(Editor::starter(), None),
        };
        let attrs = Window::default_attributes()
            .with_title(ed.title())
            .with_inner_size(winit::dpi::LogicalSize::new(1500.0, 920.0))
            .with_window_icon(icon());
        let window = Arc::new(event_loop.create_window(attrs).map_err(|e| e.to_string())?);
        let (gpu, surface) = gpu::for_window(Err(String::new()), window.clone())?;
        let caps = surface.get_capabilities(&gpu.adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or(caps.formats[0]);
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            // One frame waiting at most: what is drawn follows the mouse closely.
            desired_maximum_frame_latency: 1,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            color_space: Default::default(),
        };
        surface.configure(&gpu.device, &config);
        let themes = blockout_core::data_dir().join(dg_ui::egui_theme::FILE);
        let mut frame = Frame::new(&gpu.device, &gpu.queue, format, ed, Some(themes));
        // The window draws all the time, so nothing has to wake it when the
        // line changes.
        let updates = UpdateStatus::new(&crate::SPEC, "Blockout", &frame.ctx);
        frame.s.updates = Some(updates);
        frame.s.keep_settings(Settings::default_file());
        if let Some(path) = self.open.as_ref().filter(|p| quake::reads(p)) {
            frame.open_path(path.clone());
        }
        let egui_state = egui_winit::State::new(
            frame.ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(gpu.device.limits().max_texture_dimension_2d as usize),
        );
        Ok(State {
            title: String::new(),
            window,
            surface,
            config,
            gpu,
            egui_state,
            frame,
            locked: false,
            dialog: None,
            title_bar: None,
        })
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        match self.create(event_loop) {
            Ok(state) => {
                state.window.request_redraw();
                self.state = Some(state);
            }
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        let Some(state) = &mut self.state else { return };
        if let DeviceEvent::MouseMotion { delta } = event
            && state.frame.s.holds_mouse()
        {
            state.frame.s.look.0 += delta.0 as f32;
            state.frame.s.look.1 += delta.1 as f32;
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(state) = &mut self.state else { return };
        let pointer = matches!(
            event,
            WindowEvent::CursorMoved { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
        );
        if !(state.locked && pointer) {
            let r = state.egui_state.on_window_event(&state.window, &event);
            if r.repaint {
                state.window.request_redraw();
            }
        }
        match event {
            WindowEvent::CloseRequested => {
                state.close_level(Then::Quit, event_loop);
            }
            WindowEvent::Focused(false) if state.frame.s.play.is_some() => {
                // Let go of the mouse, but play on: a click takes it back.
                state.frame.s.mouse_free = true;
                state.window.request_redraw();
            }
            // The system's new theme takes the title bar with it.
            WindowEvent::ThemeChanged(_) if state.title_bar.is_some() => {
                state.window.set_theme(state.title_bar);
            }
            WindowEvent::Resized(size) => {
                state.config.width = size.width.max(1);
                state.config.height = size.height.max(1);
                state.surface.configure(&state.gpu.device, &state.config);
                state.window.request_redraw();
            }
            WindowEvent::DroppedFile(path) => {
                state.close_level(Then::OpenPath(path), event_loop);
            }
            WindowEvent::RedrawRequested => {
                let actions = state.redraw();
                for a in actions {
                    state.act(a, event_loop);
                }
                state.poll_dialog(event_loop);
                state.window.request_redraw();
            }
            _ => {}
        }
    }
}

impl State {
    fn redraw(&mut self) -> Vec<Action> {
        let surface_frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f)
            | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.gpu.device, &self.config);
                return Vec::new();
            }
            _ => return Vec::new(),
        };
        let view = surface_frame.texture.create_view(&Default::default());
        let raw = self.egui_state.take_egui_input(&self.window);
        let out = self.frame.draw(
            &self.gpu.device,
            &self.gpu.queue,
            &view,
            (self.config.width, self.config.height),
            raw,
        );
        self.window.pre_present_notify();
        self.gpu.queue.present(surface_frame);
        self.egui_state
            .handle_platform_output(&self.window, out.platform);
        if let Some(theme) = out.window_theme {
            self.set_title_bar(theme);
        }
        self.sync_lock();
        let title = self.frame.s.ed.title();
        if title != self.title {
            self.window.set_title(&title);
            self.title = title;
        }
        out.actions
    }

    /// Makes the title bar match the theme picked, or the system.
    fn set_title_bar(&mut self, theme: egui::SystemTheme) {
        self.title_bar = match theme {
            egui::SystemTheme::SystemDefault => None,
            egui::SystemTheme::Light => Some(Theme::Light),
            egui::SystemTheme::Dark => Some(Theme::Dark),
        };
        self.window.set_theme(self.title_bar);
        if self.title_bar.is_none() {
            // What the system is now: while a theme was picked, the window
            // may have reported that one instead.
            self.egui_state.egui_input_mut().system_theme = self.window.theme().map(|t| match t {
                Theme::Light => egui::Theme::Light,
                Theme::Dark => egui::Theme::Dark,
            });
        }
    }

    /// Locks and hides the mouse while playing, until Esc frees it.
    fn sync_lock(&mut self) {
        let want = self.frame.s.holds_mouse();
        if want == self.locked {
            return;
        }
        self.locked = want;
        if want {
            let _ = self
                .window
                .set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| self.window.set_cursor_grab(CursorGrabMode::Confined));
            self.window.set_cursor_visible(false);
        } else {
            let _ = self.window.set_cursor_grab(CursorGrabMode::None);
            self.window.set_cursor_visible(true);
        }
    }

    /// Does `then`, which closes the open level. With unsaved changes it
    /// asks first, and the answer comes back as [`Action::Answer`].
    fn close_level(&mut self, then: Then, event_loop: &ActiveEventLoop) {
        if self.frame.s.ed.dirty() {
            // The question needs the mouse, which play mode holds.
            self.frame.stop_play();
            self.frame.s.ask = Some(Ask::new(then));
        } else {
            self.go_on(then, event_loop);
        }
    }

    /// Does `then` without asking.
    fn go_on(&mut self, then: Then, event_loop: &ActiveEventLoop) {
        match then {
            Then::Quit => event_loop.exit(),
            Then::New => {
                self.frame.stop_play();
                self.frame.s.ed = Editor::new(Editor::starter(), None);
            }
            Then::Open => {
                let dialog = level_dialog().set_title("Open a level");
                self.show_dialog(Goal::Open, dialog);
            }
            Then::Import => {
                let dialog = rfd::AsyncFileDialog::new()
                    .set_title("Import a level of Quake III Arena")
                    .add_filter("Quake III Arena level", &["pk3", "bsp", "map"]);
                self.show_dialog(Goal::Open, dialog);
            }
            Then::OpenPath(path) => self.frame.open_path(path),
            Then::Update => self.update(event_loop),
        }
    }

    /// Installs the downloaded update, starts it with the open level and
    /// quits. On Windows the setup runs once this copy has quit, and starts
    /// the new one. If it fails, the status bar says why.
    fn update(&mut self, event_loop: &ActiveEventLoop) {
        let Some(updates) = &self.frame.s.updates else {
            return;
        };
        let (setup, args) = reopen(self.frame.s.ed.path.as_deref());
        if updates.restart(&setup, &args) {
            event_loop.exit();
        }
    }

    fn act(&mut self, action: Action, event_loop: &ActiveEventLoop) {
        match action {
            Action::Quit => self.close_level(Then::Quit, event_loop),
            Action::New => self.close_level(Then::New, event_loop),
            Action::Open => self.close_level(Then::Open, event_loop),
            Action::Import => self.close_level(Then::Import, event_loop),
            Action::RestartToUpdate => self.close_level(Then::Update, event_loop),
            Action::Save => self.save(None, event_loop),
            Action::SaveAs => self.save_as(None),
            Action::Export => {
                let name = format!("{}.glb", slug(&self.frame.s.ed.level.name));
                let dialog = rfd::AsyncFileDialog::new()
                    .set_title("Export to glTF")
                    .add_filter("glTF binary", &["glb"])
                    .set_file_name(name);
                self.show_dialog(Goal::Export, dialog);
            }
            Action::Answer(answer) => {
                let Some(ask) = self.frame.s.ask.take() else {
                    return;
                };
                match answer {
                    Answer::Save => self.save(Some(ask.then), event_loop),
                    Answer::DontSave => self.go_on(ask.then, event_loop),
                    Answer::Cancel => {}
                }
            }
            // The frame does these itself.
            Action::PlayFromStart | Action::PlayFromCamera | Action::StopPlay | Action::Pick(_) => {
            }
        }
    }

    /// Saves the level, then goes on with `then`. Asks where to save a level
    /// that has no file yet.
    fn save(&mut self, then: Option<Then>, event_loop: &ActiveEventLoop) {
        let ed = &mut self.frame.s.ed;
        if ed.path.is_none() {
            return self.save_as(then);
        }
        match ed.save() {
            Ok(()) => {
                if let Some(then) = then {
                    self.go_on(then, event_loop);
                }
            }
            Err(e) => ed.say(format!("Could not save: {e:#}")),
        }
    }

    fn save_as(&mut self, then: Option<Then>) {
        let name = format!(
            "{}.{}",
            slug(&self.frame.s.ed.level.name),
            blockout_core::EXTENSION
        );
        let dialog = level_dialog()
            .set_title("Save the level")
            .set_file_name(name);
        self.show_dialog(Goal::SaveAs(then), dialog);
    }

    /// Opens a file dialog over the window. One at a time.
    fn show_dialog(&mut self, goal: Goal, dialog: rfd::AsyncFileDialog) {
        if self.dialog.is_some() {
            return;
        }
        let dialog = dialog.set_parent(&*self.window);
        let picked: Pin<Box<dyn Future<Output = _>>> = match goal {
            Goal::Open => Box::pin(dialog.pick_file()),
            Goal::SaveAs(_) | Goal::Export => Box::pin(dialog.save_file()),
        };
        self.dialog = Some(Dialog { picked, goal });
    }

    /// Takes the picked file once the dialog closes. The window looks every
    /// frame, so nothing has to wake it.
    fn poll_dialog(&mut self, event_loop: &ActiveEventLoop) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let Poll::Ready(picked) = dialog
            .picked
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        else {
            return;
        };
        let goal = self.dialog.take().map(|d| d.goal);
        let (Some(goal), Some(file)) = (goal, picked) else {
            return;
        };
        let mut path = file.path().to_path_buf();
        match goal {
            Goal::Open => self.frame.open_path(path),
            Goal::SaveAs(then) => {
                if !path.to_string_lossy().ends_with(blockout_core::EXTENSION) {
                    path.set_extension(blockout_core::EXTENSION);
                }
                match self.frame.s.ed.save_as(&path) {
                    Ok(()) => {
                        if let Some(then) = then {
                            self.go_on(then, event_loop);
                        }
                    }
                    Err(e) => self.frame.s.ed.say(format!("Could not save: {e:#}")),
                }
            }
            Goal::Export => {
                let ed = &mut self.frame.s.ed;
                let result = blockout_core::gltf::export_glb(&ed.level)
                    .and_then(|bytes| Ok(std::fs::write(&path, bytes)?));
                match result {
                    Ok(()) => ed.say(format!("Exported {}", path.display())),
                    Err(e) => ed.say(format!("Could not export: {e:#}")),
                }
            }
        }
    }
}

/// What starts the new version with the level at `path`: a switch for the
/// Windows setup (`RelaunchParams` in platform/windows/installer.iss), and
/// an argument elsewhere. The path is made whole, as the new version starts
/// in another folder.
fn reopen(path: Option<&Path>) -> (dg_update::Setup, Vec<OsString>) {
    let mut setup = dg_update::Setup::default();
    let mut args = Vec::new();
    if let Some(path) = path {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let open = path.display().to_string();
        setup.params.push(("OPEN".into(), open));
        args.push(path.into_os_string());
    }
    (setup, args)
}

fn level_dialog() -> rfd::AsyncFileDialog {
    rfd::AsyncFileDialog::new().add_filter("Blockout level", &["json"])
}

/// A file name from a level title.
fn slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim_matches('_').to_string();
    if s.is_empty() { "level".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_opens_the_level_again_by_its_whole_path() {
        let (setup, args) = reopen(Some(Path::new("my levels/a.blockout.json")));
        let [arg] = &args[..] else {
            panic!("{args:?}");
        };
        let path = Path::new(arg);
        assert!(path.is_absolute(), "{path:?}");
        assert!(path.ends_with("my levels/a.blockout.json"), "{path:?}");
        let open = path.display().to_string();
        assert_eq!(setup.params, [("OPEN".to_string(), open)]);
    }

    #[test]
    fn a_level_without_a_file_is_not_opened_after_an_update() {
        let (setup, args) = reopen(None);
        assert!(setup.params.is_empty() && args.is_empty());
    }
}

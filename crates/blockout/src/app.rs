//! The window: winit events, the GPU surface, file dialogs, and the mouse
//! lock while playing.

use std::path::PathBuf;
use std::sync::Arc;

use blockout_render::gpu::{self, Gpu};
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{CursorGrabMode, Window, WindowId};

use crate::editor::Editor;
use crate::frame::Frame;
use crate::ui::Action;

struct State {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    gpu: Gpu,
    egui_state: egui_winit::State,
    frame: Frame,
    locked: bool,
    title: String,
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
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            color_space: Default::default(),
        };
        surface.configure(&gpu.device, &config);
        let frame = Frame::new(&gpu.device, &gpu.queue, format, ed);
        let egui_state = egui_winit::State::new(
            frame.ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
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
            && state.frame.s.play.is_some()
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
                if confirm_discard(&mut state.frame) {
                    event_loop.exit();
                }
            }
            WindowEvent::Focused(false) if state.frame.s.play.is_some() => {
                // Let go of the mouse when the window loses focus.
                state.frame.stop_play();
                state.window.request_redraw();
            }
            WindowEvent::Resized(size) => {
                state.config.width = size.width.max(1);
                state.config.height = size.height.max(1);
                state.surface.configure(&state.gpu.device, &state.config);
                state.window.request_redraw();
            }
            WindowEvent::DroppedFile(path) => {
                if confirm_discard(&mut state.frame) {
                    open_path(&mut state.frame, path);
                }
            }
            WindowEvent::RedrawRequested => {
                let actions = state.redraw();
                for a in actions {
                    if a == Action::Quit {
                        if confirm_discard(&mut state.frame) {
                            event_loop.exit();
                        }
                    } else {
                        file_action(&mut state.frame, a);
                    }
                }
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
        self.sync_lock();
        let title = self.frame.s.ed.title();
        if title != self.title {
            self.window.set_title(&title);
            self.title = title;
        }
        out.actions
    }

    /// Locks and hides the mouse while playing.
    fn sync_lock(&mut self) {
        let want = self.frame.s.play.is_some();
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
}

/// Asks before throwing away unsaved changes. True: go ahead.
fn confirm_discard(frame: &mut Frame) -> bool {
    if !frame.s.ed.dirty() {
        return true;
    }
    let answer = rfd::MessageDialog::new()
        .set_title("Blockout")
        .set_description("Save the changes to this level first?")
        .set_buttons(rfd::MessageButtons::YesNoCancel)
        .show();
    match answer {
        rfd::MessageDialogResult::Yes => {
            file_action(frame, Action::Save);
            !frame.s.ed.dirty()
        }
        rfd::MessageDialogResult::No => true,
        _ => false,
    }
}

fn open_path(frame: &mut Frame, path: PathBuf) {
    match Editor::open(&path) {
        Ok(ed) => {
            frame.stop_play();
            frame.s.ed = ed;
            frame.s.ed.say(format!("Opened {}", path.display()));
        }
        Err(e) => frame
            .s
            .ed
            .say(format!("Could not open {}: {e:#}", path.display())),
    }
}

fn level_dialog() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter("Blockout level", &["json"])
}

fn file_action(frame: &mut Frame, action: Action) {
    match action {
        Action::New => {
            if confirm_discard(frame) {
                frame.stop_play();
                frame.s.ed = Editor::new(Editor::starter(), None);
            }
        }
        Action::Open => {
            if confirm_discard(frame)
                && let Some(path) = level_dialog().set_title("Open a level").pick_file()
            {
                open_path(frame, path);
            }
        }
        Action::Save if frame.s.ed.path.is_some() => {
            if let Err(e) = frame.s.ed.save() {
                frame.s.ed.say(format!("Could not save: {e:#}"));
            }
        }
        Action::Save | Action::SaveAs => {
            let name = format!(
                "{}.{}",
                slug(&frame.s.ed.level.name),
                blockout_core::EXTENSION
            );
            if let Some(mut path) = level_dialog()
                .set_title("Save the level")
                .set_file_name(name)
                .save_file()
            {
                if !path.to_string_lossy().ends_with(blockout_core::EXTENSION) {
                    path.set_extension(blockout_core::EXTENSION);
                }
                if let Err(e) = frame.s.ed.save_as(&path) {
                    frame.s.ed.say(format!("Could not save: {e:#}"));
                }
            }
        }
        Action::Export => {
            let name = format!("{}.glb", slug(&frame.s.ed.level.name));
            if let Some(path) = rfd::FileDialog::new()
                .set_title("Export to glTF")
                .add_filter("glTF binary", &["glb"])
                .set_file_name(name)
                .save_file()
            {
                let result = blockout_core::gltf::export_glb(&frame.s.ed.level)
                    .and_then(|bytes| Ok(std::fs::write(&path, bytes)?));
                match result {
                    Ok(()) => frame.s.ed.say(format!("Exported {}", path.display())),
                    Err(e) => frame.s.ed.say(format!("Could not export: {e:#}")),
                }
            }
        }
        _ => {}
    }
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

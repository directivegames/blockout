//! The app driven by made-up mouse and keyboard input, drawn off screen.
//! Each test skips itself when no GPU (or software stand-in) opens.

use blockout_core::level::{Level, Piece};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
use glam::Vec2;

use crate::editor::{Editor, Layout, Tool};
use crate::frame::Frame;
use crate::ui::{Action, Answer, Ask, Then};

const W: u32 = 1400;
const H: u32 = 900;

/// Some GPU drivers crash when tests open devices at the same time, so
/// the tests take turns.
static GPU_TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Rig {
    _turn: std::sync::MutexGuard<'static, ()>,
    gpu: blockout_render::gpu::Gpu,
    view: wgpu::TextureView,
    frame: Frame,
    time: f64,
    events: Vec<Event>,
    mods: Modifiers,
    sent_mods: Modifiers,
    /// What the window was asked to do.
    actions: Vec<Action>,
    /// What the title bar was last told to be.
    title_bar: Option<egui::SystemTheme>,
}

impl Rig {
    fn new(level: Level, path: Option<std::path::PathBuf>) -> Option<Self> {
        let turn = GPU_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let gpu = blockout_render::gpu::open().ok()?;
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let mut ed = Editor::new(level, path);
        ed.layout = Layout::Plan;
        let frame = Frame::new(&gpu.device, &gpu.queue, format, ed, None);
        let mut rig = Self {
            _turn: turn,
            gpu,
            view,
            frame,
            time: 0.0,
            events: Vec::new(),
            mods: Modifiers::NONE,
            sent_mods: Modifiers::NONE,
            actions: Vec::new(),
            title_bar: None,
        };
        rig.step(3);
        Some(rig)
    }

    fn ed(&mut self) -> &mut Editor {
        &mut self.frame.s.ed
    }

    /// Runs `n` frames, a sixtieth of a second apart; queued events go
    /// into the first.
    fn step(&mut self, n: usize) {
        if self.mods != self.sent_mods {
            self.sent_mods = self.mods;
            self.events.insert(0, Event::ModifiersChanged(self.mods));
        }
        for _ in 0..n {
            self.time += 1.0 / 60.0;
            let raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(W as f32, H as f32))),
                time: Some(self.time),
                predicted_dt: 1.0 / 60.0,
                events: std::mem::take(&mut self.events),
                ..Default::default()
            };
            let out = self
                .frame
                .draw(&self.gpu.device, &self.gpu.queue, &self.view, (W, H), raw);
            self.actions.extend(out.actions);
            self.title_bar = out.window_theme.or(self.title_bar);
        }
    }

    /// Where a world point (x, z) is in the plan view.
    fn plan(&mut self, x: f32, z: f32) -> Pos2 {
        let ed = self.ed();
        let rect = ed.plan_rect.expect("the plan view was drawn");
        let p = (Vec2::new(x, z) - ed.plan.center) * ed.plan.scale;
        rect.center() + vec2(p.x, p.y)
    }

    fn press(&mut self, at: Pos2) {
        self.events.push(Event::PointerMoved(at));
        self.step(1);
        self.events.push(Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: self.mods,
        });
        self.step(1);
    }

    fn release(&mut self, at: Pos2) {
        self.events.push(Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: self.mods,
        });
        self.step(2);
    }

    fn click(&mut self, at: Pos2) {
        self.press(at);
        self.release(at);
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.press(from);
        for i in 1..=8 {
            let t = i as f32 / 8.0;
            self.events
                .push(Event::PointerMoved(from + (to - from) * t));
            self.step(1);
        }
        self.release(to);
    }

    fn key(&mut self, key: Key, down: bool) {
        self.events.push(Event::Key {
            key,
            physical_key: None,
            pressed: down,
            repeat: false,
            modifiers: self.mods,
        });
    }

    fn tap(&mut self, key: Key) {
        self.key(key, true);
        self.step(1);
        self.key(key, false);
        self.step(1);
    }
}

fn demo() -> Level {
    Level::from_json(include_str!("../../../examples/demo.blockout.json")).unwrap()
}

fn position(ed: &Editor, name: &str) -> [f32; 3] {
    ed.level.get(name).unwrap().position().unwrap()
}

#[test]
fn clicking_a_piece_in_the_plan_selects_it() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    let at = rig.plan(-3.0, -1.5); // the lobby desk
    rig.click(at);
    assert_eq!(rig.ed().selection, vec!["lobby_desk".to_string()]);
    rig.tap(Key::Escape);
    assert!(rig.ed().selection.is_empty());
}

#[test]
fn dragging_a_piece_moves_it_on_the_grid_as_one_undo_step() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    let before = position(rig.ed(), "lobby_desk");
    let from = rig.plan(before[0], before[2]);
    let to = rig.plan(before[0] + 2.1, before[2] + 1.0);
    rig.drag(from, to);
    let after = position(rig.ed(), "lobby_desk");
    assert_eq!(after, [before[0] + 2.0, before[1], before[2] + 1.0]);
    assert_eq!(rig.ed().history.undo_label(), Some("Move lobby_desk"));
    rig.mods = Modifiers::COMMAND;
    rig.tap(Key::Z);
    rig.mods = Modifiers::NONE;
    assert_eq!(position(rig.ed(), "lobby_desk"), before);
}

#[test]
fn the_room_tool_draws_a_room_and_the_checks_rerun() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    let rooms = |ed: &Editor| {
        ed.level
            .pieces
            .iter()
            .filter(|p| matches!(p, Piece::Room(_)))
            .count()
    };
    let n = rooms(rig.ed());
    rig.ed().tool = Tool::Room;
    let a = rig.plan(20.0, -20.0);
    let b = rig.plan(26.0, -12.0);
    rig.drag(a, b);
    assert_eq!(rooms(rig.ed()), n + 1);
    let name = rig.ed().selection[0].clone();
    let Some(Piece::Room(r)) = rig.ed().level.get(&name) else {
        panic!("the new room is selected")
    };
    assert_eq!((r.w, r.d, r.x, r.z), (6.0, 8.0, 23.0, -16.0));
    assert_eq!(rig.ed().tool, Tool::Select);
    // The checks know about it: a room nobody can walk into.
    assert!(rig.ed().report.stats.reachable < 1.0);
}

#[test]
fn arrow_keys_nudge_and_delete_removes() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    rig.ed().select(Some("cover_1"), false);
    let before = position(rig.ed(), "cover_1");
    rig.tap(Key::ArrowRight);
    rig.tap(Key::ArrowUp);
    let after = position(rig.ed(), "cover_1");
    assert_eq!(after, [before[0] + 0.25, before[1], before[2] - 0.25]);
    rig.tap(Key::Delete);
    assert!(rig.ed().level.get("cover_1").is_none());
}

#[test]
fn playing_walks_forward_and_leaves_a_trail() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    rig.tap(Key::P);
    assert!(rig.frame.s.play.is_some(), "P starts play mode");
    rig.step(30); // land
    let start = rig.frame.s.play.as_ref().unwrap().state().feet;
    rig.key(Key::W, true);
    rig.step(60);
    rig.key(Key::W, false);
    rig.step(2);
    let feet = rig.frame.s.play.as_ref().unwrap().state().feet;
    // The start faces north: one second of walking goes about 4.5 m north.
    let moved = start.z - feet.z;
    assert!((3.0..=5.5).contains(&moved), "moved {moved} m north");
    rig.tap(Key::Escape);
    assert!(rig.frame.s.play.is_none(), "Esc stops play mode");
    assert_eq!(rig.ed().trails.len(), 1);
    assert!(rig.ed().trails[0].len() > 5);
}

#[test]
fn a_change_on_disk_is_reloaded_as_an_undo_step() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.blockout.json");
    demo().save(&path).unwrap();
    let level = Level::load(&path).unwrap();
    let Some(mut rig) = Rig::new(level, Some(path.clone())) else {
        return;
    };
    let mut changed = demo();
    changed.name = "Changed by an agent".into();
    std::thread::sleep(std::time::Duration::from_millis(50));
    changed.save(&path).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(450));
    rig.step(2);
    assert_eq!(rig.ed().level.name, "Changed by an agent");
    assert!(!rig.ed().dirty());
    rig.ed().undo();
    assert_eq!(rig.ed().level.name, demo().name);
}

#[test]
fn the_question_about_unsaved_changes_takes_the_keys_until_it_is_answered() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    let answers = |rig: &mut Rig, key| {
        rig.frame.s.ask = Some(Ask::new(Then::Quit));
        rig.step(3);
        rig.actions.clear();
        rig.tap(key);
        std::mem::take(&mut rig.actions)
    };
    assert_eq!(
        answers(&mut rig, Key::Enter),
        [Action::Answer(Answer::Save)],
        "Enter saves"
    );
    assert_eq!(
        answers(&mut rig, Key::Escape)[0],
        Action::Answer(Answer::Cancel)
    );
    assert_eq!(answers(&mut rig, Key::P), [], "the level's keys are off");
    rig.frame.s.ask = None;
    rig.step(2);
    rig.actions.clear();
    rig.mods = Modifiers::COMMAND;
    rig.tap(Key::S);
    assert_eq!(rig.actions, [Action::Save], "and on again afterwards");
}

#[test]
fn the_open_theme_list_has_the_arrow_keys_and_the_title_bar_follows_it() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    rig.ed().select(Some("cover_1"), false);
    let before = position(rig.ed(), "cover_1");
    let ctx = rig.frame.ctx.clone();
    rig.frame.s.themes.toggle(&ctx);
    rig.step(3);
    rig.tap(Key::End);
    rig.step(1);
    assert_eq!(dg_ui::egui_theme::current(&ctx).name, "Tokyo Night");
    assert_eq!(rig.title_bar, Some(egui::SystemTheme::Dark));
    rig.tap(Key::Escape);
    rig.step(1);
    assert_eq!(dg_ui::egui_theme::current(&ctx).name, "GitHub Light");
    assert_eq!(rig.title_bar, Some(egui::SystemTheme::Light));
    assert_eq!(position(rig.ed(), "cover_1"), before, "nothing moved");
    assert!(rig.ed().selection.iter().any(|n| n == "cover_1"));
    rig.tap(Key::ArrowLeft);
    assert_ne!(position(rig.ed(), "cover_1"), before, "and now it does");
}

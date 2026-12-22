//! The app driven by made-up mouse and keyboard input, drawn off screen.
//! Each test skips itself when no GPU (or software stand-in) opens.

use blockout_core::level::{Block, Brush, Level, MarkerType, Piece, Preset, Role};
use blockout_core::settings::Settings;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
use glam::{Vec2, Vec3};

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

    fn stop_play(&mut self) {
        self.mods = Modifiers::CTRL | Modifiers::COMMAND;
        self.tap(Key::P);
        self.mods = Modifiers::NONE;
        self.step(1);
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
fn the_room_tool_draws_a_room_and_a_build_checks_it() {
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
    assert_eq!(rig.ed().tool, Tool::Move);
    // The checks know about it: a room nobody can walk into.
    rig.ed().finish_checks();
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
    rig.stop_play();
    assert!(rig.frame.s.play.is_none(), "Ctrl+P stops play mode");
    assert_eq!(rig.ed().trails.len(), 1);
    assert!(rig.ed().trails[0].len() > 5);
    // It shows only when asked for, in View > Show play trails.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    rig.frame.s.keep_settings(file.clone());
    assert!(!rig.frame.s.settings.show_trails);
    rig.tap(Key::F10);
    for key in [Key::ArrowRight, Key::ArrowRight, Key::End] {
        rig.tap(key);
    }
    for key in [Key::ArrowUp, Key::ArrowUp, Key::ArrowUp, Key::Enter] {
        rig.tap(key);
    }
    rig.step(2);
    assert!(Settings::load(&file).show_trails);
}

#[test]
fn m_hides_and_shows_the_map_while_playing_and_is_remembered() {
    let Some(mut rig) = Rig::new(two_floors(), None) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    rig.frame.s.keep_settings(file.clone());
    rig.tap(Key::P);
    assert!(rig.frame.s.settings.show_map, "on until it is turned off");
    rig.tap(Key::M);
    assert!(!Settings::load(&file).show_map);
    rig.tap(Key::M);
    assert!(Settings::load(&file).show_map);
}

#[test]
fn l_turns_the_realistic_light_off_and_on_and_is_remembered() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    rig.frame.s.keep_settings(file.clone());
    rig.tap(Key::P);
    rig.tap(Key::V);
    assert!(rig.frame.s.settings.realistic, "on until it is turned off");
    rig.step(3);
    rig.tap(Key::L);
    rig.step(3);
    assert!(!Settings::load(&file).realistic);
    rig.tap(Key::L);
    assert!(Settings::load(&file).realistic);
}

#[test]
fn the_body_shows_from_behind_and_only_its_shadow_from_its_eyes() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    rig.tap(Key::P);
    rig.step(30);
    let hidden = |rig: &Rig| {
        let play = rig.frame.s.play.as_ref().unwrap();
        let (tris, seen) = play.figure(&play.camera(&rig.frame.s.ed.level));
        assert!(tris.vertices.iter().flat_map(|v| v.pos).all(f32::is_finite));
        seen < tris.indices.len() as u32
    };
    assert!(hidden(&rig));
    rig.tap(Key::V);
    assert!(!hidden(&rig));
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

#[test]
fn dragging_the_bar_between_the_views_resizes_them_and_is_remembered() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    rig.frame.s.keep_settings(file.clone());
    rig.ed().layout = Layout::Split;
    rig.step(2);
    let plan = |rig: &mut Rig| rig.ed().plan_rect.unwrap();
    let before = plan(&mut rig);
    let bar = before.left_center() - vec2(3.0, 0.0);
    rig.drag(bar, bar - vec2(150.0, 0.0));
    let after = plan(&mut rig);
    assert!((before.left() - after.left() - 150.0).abs() < 1.0);
    assert_eq!(before.right(), after.right());
    let kept = Settings::load(&file).split;
    assert!(kept < 0.5 && kept == rig.frame.s.settings.split, "{kept}");

    // It stops before either view is gone.
    let bar = after.left_center() - vec2(3.0, 0.0);
    rig.drag(bar, bar - vec2(900.0, 0.0));
    assert!(plan(&mut rig).left() > before.left() - before.width());
    let bar = plan(&mut rig).left_center() - vec2(3.0, 0.0);
    rig.click(bar);
    rig.click(bar);
    assert!((plan(&mut rig).left() - before.left()).abs() < 1.0);
    // The level was not touched by any of it.
    assert!(rig.ed().selection.is_empty() && !rig.ed().dirty());
}

#[test]
fn f3_hides_and_shows_the_fps_and_is_remembered() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    rig.frame.s.keep_settings(file.clone());
    assert!(rig.frame.s.settings.show_fps, "on until it is turned off");
    rig.tap(Key::F3);
    assert!(!Settings::load(&file).show_fps);
    rig.tap(Key::P);
    rig.tap(Key::F3);
    assert!(rig.frame.s.play.is_some(), "it works while playing too");
    assert!(Settings::load(&file).show_fps);
}

#[test]
fn the_checks_wait_for_ctrl_b() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    let build = |rig: &mut Rig| {
        rig.mods = Modifiers::COMMAND;
        rig.tap(Key::B);
        rig.mods = Modifiers::NONE;
        for _ in 0..2000 {
            if !rig.ed().checks_old {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            rig.step(1);
        }
    };
    assert!(rig.ed().report.route.is_some());
    assert!(!rig.ed().checks_old, "a level just opened is checked");
    rig.ed().select(Some("goal"), false);
    rig.tap(Key::Delete);
    let shapes = rig.ed().scene_version;
    std::thread::sleep(std::time::Duration::from_millis(300));
    rig.step(3);
    assert!(rig.ed().checks_old && rig.ed().report.route.is_some());
    build(&mut rig);
    assert!(!rig.ed().checks_old && rig.ed().report.route.is_none());
    assert!(rig.ed().scene_version > shapes, "the 3D view shows them");
    assert_eq!(rig.ed().tool, Tool::Move, "B alone is the block tool");

    // The banner over the views builds too, and goes away.
    rig.ed().select(Some("cover_1"), false);
    rig.tap(Key::ArrowRight);
    let banner = rig.ed().plan_rect.unwrap().center_top() + vec2(0.0, 15.0);
    rig.click(banner);
    assert_eq!(rig.ed().selection, ["cover_1"], "the plan is under it");
    rig.ed().finish_checks();
    let now = position(rig.ed(), "cover_1");
    rig.click(banner);
    assert_ne!(rig.ed().selection, ["cover_1"], "the plan has the clicks");
    assert_eq!(position(rig.ed(), "cover_1"), now);

    rig.ed().seal();
    // Taking a change back makes the old results right again.
    rig.ed().select(Some("cover_1"), false);
    rig.tap(Key::ArrowRight);
    assert!(rig.ed().checks_old);
    rig.ed().undo();
    assert!(!rig.ed().checks_old);
}

#[test]
fn a_build_asked_for_while_the_checks_run_checks_the_last_change() {
    let mut ed = Editor::new(demo(), None);
    ed.select(Some("cover_1"), false);
    ed.nudge([0.25, 0.0, 0.0]);
    ed.build_checks();
    // The second change comes long before the checks of the first are done.
    ed.select(Some("goal"), false);
    ed.delete_selection();
    assert!(ed.report.route.is_some(), "the old report stays until then");
    ed.finish_checks();
    assert!(ed.report.route.is_none(), "the last change counts");
    assert!(!ed.checks_old);
}

/// Two rooms on top of each other, with stairs between them.
fn two_floors() -> Level {
    let text = r#"{"format":"blockout/1","name":"Two floors","pieces":[
        {"kind":"room","name":"down","w":12,"d":10,"h":3.5,"ceiling":true},
        {"kind":"room","name":"up","y":3.7,"w":12,"d":10,"h":3.5},
        {"kind":"stairs","name":"stairs","x":-4,"w":2,"d":6,"h":3.7},
        {"kind":"cut","name":"well","x":-4,"y":3.3,"w":2,"d":6,"h":0.6},
        {"kind":"block","name":"crate","x":2,"z":1},
        {"kind":"marker","name":"start","marker":"start","x":3,"z":3},
        {"kind":"marker","name":"goal","marker":"goal","x":3,"y":3.7,"z":3}]}"#;
    Level::from_json(text).unwrap()
}

/// The name of the floor on screen.
fn floor(rig: &mut Rig) -> Option<String> {
    let ed = rig.ed();
    ed.floor_shown().map(|f| ed.floors.list()[f].name.clone())
}

#[test]
fn page_up_and_down_go_to_the_next_floor_and_new_pieces_go_there() {
    let Some(mut rig) = Rig::new(two_floors(), None) else {
        return;
    };
    assert_eq!(floor(&mut rig).as_deref(), Some("Ground"), "the start's");
    rig.tap(Key::PageDown);
    assert_eq!(floor(&mut rig).as_deref(), Some("Ground"), "the lowest");
    rig.tap(Key::PageUp);
    assert_eq!(floor(&mut rig).as_deref(), Some("Upper"));
    // The crate is on the floor below: a click there gets the room.
    let at = rig.plan(2.0, 1.0);
    rig.click(at);
    assert_eq!(rig.ed().selection, ["up"]);
    for (tool, kind) in [(Tool::Room, "room"), (Tool::Pillar, "pillar")] {
        rig.ed().tool = tool;
        let at = rig.plan(2.0, 1.0);
        rig.click(at);
        let name = rig.ed().selection[0].clone();
        assert_eq!(rig.ed().level.get(&name).unwrap().kind(), kind);
        assert_eq!(position(rig.ed(), &name)[1], 3.7);
    }
    assert_eq!(floor(&mut rig).as_deref(), Some("Upper"));
}

#[test]
fn selecting_or_moving_a_piece_to_another_floor_goes_there_too() {
    let Some(mut rig) = Rig::new(two_floors(), None) else {
        return;
    };
    rig.ed().select(Some("goal"), false);
    assert_eq!(floor(&mut rig).as_deref(), Some("Upper"));
    rig.ed().select_all(vec!["crate".into()]);
    assert_eq!(floor(&mut rig).as_deref(), Some("Ground"));
    rig.ed().nudge([0.0, 3.7, 0.0]);
    assert_eq!(floor(&mut rig).as_deref(), Some("Upper"));
    rig.ed().undo();
    assert_eq!(floor(&mut rig).as_deref(), Some("Ground"));
    // Going to another floor by hand lets go of the piece.
    rig.ed().show_floor(Some(1));
    assert!(rig.ed().selection.is_empty());
    rig.step(2);
    assert_eq!(floor(&mut rig).as_deref(), Some("Upper"));
}

#[test]
fn the_tree_goes_where_it_is_clicked_and_the_arrow_keys_walk_it() {
    let Some(mut rig) = Rig::new(two_floors(), None) else {
        return;
    };
    let text = |rig: &mut Rig| rig.frame.s.tree.text(&rig.frame.s.ed);
    let all = [
        "Floors",
        "  Upper",
        "    up",
        "    well",
        "    goal",
        "  Ground",
        "    down",
        "    stairs",
        "    crate",
        "    start",
    ];
    assert_eq!(text(&mut rig), all);
    // Lines are 22 points high and end at the bottom of the header.
    let place = rig.frame.s.tree.place();
    let line = |i: usize| Pos2::new(place.left() + 110.0, place.top() + 45.0 + 22.0 * i as f32);
    rig.click(line(4));
    assert_eq!(rig.ed().selection, ["goal"]);
    assert_eq!(floor(&mut rig).as_deref(), Some("Upper"), "it goes there");

    // Down to the next floor, and into it: nothing is nudged.
    let before = rig.ed().level.clone();
    rig.tap(Key::ArrowDown);
    assert_eq!(floor(&mut rig).as_deref(), Some("Ground"));
    assert!(rig.ed().selection.is_empty());
    rig.tap(Key::ArrowDown);
    assert_eq!(rig.ed().selection, ["down"]);
    // Left goes to the floor, and closes it; right opens it again.
    rig.tap(Key::ArrowLeft);
    rig.tap(Key::ArrowLeft);
    assert_eq!(text(&mut rig).last().unwrap(), "  Ground");
    rig.tap(Key::ArrowRight);
    assert_eq!(text(&mut rig), all);
    rig.tap(Key::Home);
    assert_eq!(floor(&mut rig), None, "all floors");
    assert_eq!(rig.ed().level, before);

    // After a click in the plan the arrows nudge again.
    rig.ed().show_floor(Some(0));
    rig.step(1);
    let at = rig.plan(2.0, 1.0);
    rig.click(at);
    assert_eq!(rig.ed().selection, ["crate"]);
    rig.tap(Key::ArrowRight);
    assert_eq!(position(rig.ed(), "crate")[0], 2.25);
}

#[test]
fn the_menus_work_without_a_mouse() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    let tap_alt = |rig: &mut Rig| {
        for mods in [Modifiers::ALT, Modifiers::NONE] {
            rig.mods = mods;
            rig.step(1);
        }
        rig.step(1);
    };
    let menu_open = |rig: &Rig| egui::Popup::is_any_open(&rig.frame.ctx);
    rig.ed().select(Some("cover_1"), false);
    let before = rig.ed().level.clone();

    // Alt, right to View, down to "3D only".
    tap_alt(&mut rig);
    assert!(menu_open(&rig));
    for key in [Key::ArrowRight, Key::ArrowRight, Key::ArrowDown, Key::Enter] {
        rig.tap(key);
    }
    rig.step(1);
    assert!(!menu_open(&rig));
    assert_eq!(rig.ed().layout, Layout::ThreeD);

    // Left from the first menu goes round to the last one, up to its end.
    rig.tap(Key::F10);
    for key in [Key::ArrowLeft, Key::ArrowLeft, Key::ArrowUp] {
        rig.tap(key);
    }
    rig.actions.clear();
    rig.tap(Key::Enter);
    rig.step(2);
    assert!(rig.frame.s.play.is_some(), "Play from Camera");
    rig.stop_play();

    // Alt+E opens Edit. Esc closes it and leaves the selection alone.
    rig.mods = Modifiers::ALT;
    rig.tap(Key::E);
    rig.mods = Modifiers::NONE;
    rig.step(2);
    assert!(menu_open(&rig));
    rig.tap(Key::P);
    assert!(rig.frame.s.play.is_none(), "the level's keys are off");
    rig.tap(Key::Escape);
    rig.step(1);
    assert!(!menu_open(&rig));
    assert_eq!(rig.ed().selection, ["cover_1"]);
    assert_eq!(rig.ed().level, before, "the arrows moved nothing");
    rig.tap(Key::ArrowRight);
    assert_ne!(rig.ed().level, before, "and now they do");

    // The theme list takes over from the menu that opens it.
    rig.tap(Key::F10);
    for key in [
        Key::ArrowRight,
        Key::ArrowRight,
        Key::End,
        Key::ArrowUp,
        Key::ArrowUp,
    ] {
        rig.tap(key);
    }
    rig.tap(Key::Enter);
    rig.step(2);
    assert!(rig.frame.s.themes.is_open());
    rig.tap(Key::Escape);

    // Alt with a click is not a tap.
    rig.mods = Modifiers::ALT;
    rig.click(Pos2::new(700.0, 500.0));
    rig.mods = Modifiers::NONE;
    rig.step(2);
    assert!(!menu_open(&rig));
}

#[test]
fn the_mouse_goes_from_an_open_menu_to_the_next() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    rig.click(Pos2::new(18.0, 12.0));
    let menus = |rig: &Rig| rig.frame.s.menu_keys.open_menu(&rig.frame.ctx);
    assert_eq!(menus(&rig), Some("File"));
    rig.events.push(Event::PointerMoved(Pos2::new(88.0, 12.0)));
    rig.step(3);
    assert_eq!(menus(&rig), Some("View"));
    // The mouse resting there does not undo what the keys do.
    rig.tap(Key::ArrowRight);
    rig.step(3);
    assert_eq!(menus(&rig), Some("Play"));
}

#[test]
fn selecting_a_piece_opens_its_floor_in_the_tree() {
    let Some(mut rig) = Rig::new(two_floors(), None) else {
        return;
    };
    let line = |rig: &Rig, i: usize, x: f32| {
        let place = rig.frame.s.tree.place();
        Pos2::new(place.left() + x, place.top() + 45.0 + 22.0 * i as f32)
    };
    let len = |rig: &Rig| rig.frame.s.tree.text(&rig.frame.s.ed).len();
    // The triangle closes a floor without going to it.
    let at = line(&rig, 1, 32.0);
    rig.click(at);
    assert_eq!(len(&rig), 7);
    assert_eq!(floor(&mut rig).as_deref(), Some("Ground"));
    rig.ed().select(Some("goal"), false);
    rig.step(2);
    assert_eq!(len(&rig), 10);
}

#[test]
fn delete_in_the_tree_takes_away_a_floor_alone_or_with_its_pieces() {
    let Some(mut rig) = Rig::new(two_floors(), None) else {
        return;
    };
    let place = rig.frame.s.tree.place();
    rig.click(place.left_top() + vec2(110.0, 45.0 + 22.0));
    assert_eq!(floor(&mut rig).as_deref(), Some("Upper"));
    rig.tap(Key::Delete);
    assert_eq!(floor(&mut rig).as_deref(), Some("Ground"));
    assert_eq!(rig.ed().floors.list().len(), 1);
    assert_eq!(rig.ed().level.pieces.len(), 7, "the pieces stay");
    rig.tap(Key::Delete);
    assert_eq!(rig.ed().floors.list().len(), 1, "the last floor stays");
    rig.ed().undo();
    rig.ed().remove_floor(1, true);
    assert_eq!(rig.ed().floors.list().len(), 1);
    assert_eq!(rig.ed().level.pieces.len(), 4);
    rig.ed().undo();
    assert_eq!(rig.ed().level, two_floors(), "one undo step");
}

#[test]
fn clicking_the_side_view_goes_to_that_floor() {
    let Some(mut rig) = Rig::new(two_floors(), None) else {
        return;
    };
    let strip = rig.ed().plan_rect.unwrap();
    let upper = Pos2::new(strip.center().x, strip.bottom() + 45.0);
    rig.click(upper);
    assert_eq!(floor(&mut rig).as_deref(), Some("Upper"));
    rig.click(upper + vec2(0.0, 60.0));
    assert_eq!(floor(&mut rig).as_deref(), Some("Ground"));
}

#[test]
fn an_added_floor_is_shown_and_undo_takes_it_away() {
    let mut ed = Editor::new(two_floors(), None);
    let shown = |ed: &Editor| ed.floors.list()[ed.floor_shown().unwrap()].clone();
    ed.add_floor(None);
    assert_eq!((shown(&ed).name.as_str(), shown(&ed).y), ("Upper 2", 7.4));
    ed.add_floor(Some(ed.floors.next_down()));
    assert_eq!((shown(&ed).name.as_str(), shown(&ed).y), ("Basement", -3.7));
    ed.undo();
    assert_eq!(shown(&ed).name, "Ground", "the nearest one left");
    assert!(!ed.checks_old, "empty floors change nothing for the player");
}

/// The one piece of this kind that a tool has just made.
fn made(rig: &mut Rig, kind: &str) -> Piece {
    let ed = rig.ed();
    assert_eq!(ed.selection.len(), 1, "the new {kind} is selected");
    let p = ed.level.get(&ed.selection[0]).unwrap().clone();
    assert_eq!(p.kind(), kind);
    p
}

#[test]
fn every_tool_makes_its_piece() {
    let empty = Level::new("t", Preset::Arena);
    let Some(mut rig) = Rig::new(empty, None) else {
        return;
    };
    for (i, (tool, kind)) in [
        (Tool::Brush, "brush"),
        (Tool::Curve, "curve"),
        (Tool::Lift, "lift"),
        (Tool::JumpPad, "jump_pad"),
        (Tool::Teleporter, "teleporter"),
        (Tool::Marker(MarkerType::Spawn), "spawn"),
        (Tool::Lamp, "lamp"),
    ]
    .into_iter()
    .enumerate()
    {
        rig.tap(Key::Escape);
        rig.ed().tool = tool;
        let x = i as f32 * 3.0 - 8.0;
        let (a, b) = (rig.plan(x, -2.0), rig.plan(x + 2.0, 1.0));
        // Markers and lamps go where the mouse clicks.
        if matches!(kind, "spawn" | "lamp") {
            rig.click(a);
        } else {
            rig.drag(a, b);
        }
        made(&mut rig, kind);
        assert_eq!(rig.ed().tool, Tool::Move);
    }
    assert_eq!(rig.ed().level.pieces.len(), 7);
    rig.ed().level.validate().unwrap();
    // They show in the 3D view, and play mode starts with them.
    rig.ed().layout = Layout::Split;
    rig.step(2);
    rig.tap(Key::P);
    rig.step(10);
    assert!(rig.frame.s.play.is_some());
}

#[test]
fn dragging_a_corner_of_a_brush_moves_the_corners_above_and_below_with_it() {
    let mut level = Level::new("t", Preset::Fps);
    level.pieces.push(Piece::Brush(Brush {
        name: "b".into(),
        points: Brush::prism(&[[-2.0, -2.0], [2.0, -2.0], [2.0, 2.0], [-2.0, 2.0]], 2.0),
        ..Brush::default()
    }));
    let Some(mut rig) = Rig::new(level, None) else {
        return;
    };
    rig.ed().select(Some("b"), false);
    rig.step(1);
    let corners = |rig: &mut Rig| {
        let Some(Piece::Brush(b)) = rig.ed().level.get("b").cloned() else {
            panic!()
        };
        b.corners()
    };
    let before = corners(&mut rig);
    let at = before[0];
    let (from, to) = (rig.plan(at.x, at.z), rig.plan(at.x * 2.0, at.z * 1.5));
    rig.drag(from, to);
    let after = corners(&mut rig);
    let moved = |c: &glam::Vec3| (c.x - at.x * 2.0).abs() < 0.01 && (c.z - at.z * 1.5).abs() < 0.01;
    assert_eq!(after.iter().filter(|c| moved(c)).count(), 2, "{after:?}");
    let still = after
        .iter()
        .filter(|c| before.iter().any(|b| b.distance(**c) < 0.01));
    assert_eq!(still.count(), before.len() - 2);
    assert!(rig.ed().history.can_undo());
}

#[test]
fn dragging_the_target_of_a_jump_pad_aims_it() {
    let empty = Level::new("t", Preset::Arena);
    let Some(mut rig) = Rig::new(empty, None) else {
        return;
    };
    rig.ed().tool = Tool::JumpPad;
    let (a, b) = (rig.plan(-1.0, 3.0), rig.plan(1.0, 5.0));
    rig.drag(a, b);
    let Piece::JumpPad(pad) = made(&mut rig, "jump_pad") else {
        panic!()
    };
    let (from, to) = (rig.plan(pad.to_x, pad.to_z), rig.plan(-5.0, -6.0));
    rig.drag(from, to);
    let Piece::JumpPad(after) = made(&mut rig, "jump_pad") else {
        panic!()
    };
    assert_eq!((after.to_x, after.to_z, after.to_y), (-5.0, -6.0, pad.to_y));
    assert_eq!((after.x, after.z), (pad.x, pad.z));
}

#[test]
fn a_quake_level_opens_as_an_unsaved_level() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("box.map");
    let side =
        |a: &str, b: &str, c: &str| format!("( {a} ) ( {b} ) ( {c} ) base/floor 0 0 0 1 1\n");
    let map = [
        "{\n\"classname\" \"worldspawn\"\n\"message\" \"Box\"\n{\n".to_string(),
        side("-256 0 0", "-256 1 0", "-256 0 1"),
        side("256 0 0", "256 0 1", "256 1 0"),
        side("0 -256 0", "0 -256 1", "1 -256 0"),
        side("0 256 0", "1 256 0", "0 256 1"),
        side("0 0 -16", "1 0 -16", "0 1 -16"),
        side("0 0 0", "0 1 0", "1 0 0"),
        "}\n}\n{\n\"classname\" \"info_player_deathmatch\"\n\"origin\" \"0 0 32\"\n}\n".to_string(),
    ]
    .concat();
    std::fs::write(&path, map).unwrap();
    rig.frame.open_path(path.clone());
    rig.step(2);
    assert_eq!(rig.ed().level.name, "box: Box");
    assert_eq!(rig.ed().level.pieces.len(), 2);
    assert!(rig.ed().path.is_none() && rig.ed().dirty());
    assert!(rig.ed().hide_blockers);
    // A damaged one leaves the open level alone.
    std::fs::write(&path, "{ nonsense").unwrap();
    rig.frame.open_path(path);
    assert_eq!(rig.ed().level.name, "box: Box");
}

#[test]
fn a_file_with_several_levels_asks_which_and_escape_closes_the_list() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    let name = rig.ed().level.name.clone();
    rig.frame.s.pick = Some(crate::ui::Pick {
        path: "missing.pk3".into(),
        names: (0..40).map(|i| format!("q3dm{i}")).collect(),
    });
    rig.step(3);
    // The list has the keyboard: P does not start play mode.
    rig.tap(Key::P);
    assert!(rig.frame.s.play.is_none());
    rig.tap(Key::Escape);
    assert!(rig.frame.s.pick.is_none());
    assert_eq!(rig.ed().level.name, name);
}

#[test]
fn escape_frees_the_mouse_and_play_goes_on() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    let middle = Pos2::new(W as f32 / 2.0, H as f32 / 2.0);
    rig.tap(Key::P);
    assert!(rig.frame.s.holds_mouse());
    rig.tap(Key::Escape);
    assert!(rig.frame.s.play.is_some(), "Esc does not stop play mode");
    assert!(!rig.frame.s.holds_mouse());
    // Esc again takes the mouse back.
    rig.tap(Key::Escape);
    assert!(rig.frame.s.play.is_some() && rig.frame.s.holds_mouse());
    rig.tap(Key::Escape);
    assert!(!rig.frame.s.holds_mouse());
    // A click in the view takes the mouse back.
    rig.click(middle);
    assert!(rig.frame.s.play.is_some() && rig.frame.s.holds_mouse());
    // The card that shows while the mouse is free has the way out.
    rig.tap(Key::Escape);
    let button = Pos2::new(middle.x, H as f32 * 0.3 + 16.0);
    rig.click(button);
    assert!(rig.frame.s.play.is_none(), "Stop playing");
    // The next time, playing has the mouse from the start.
    rig.tap(Key::P);
    assert!(rig.frame.s.holds_mouse());
}

#[test]
fn the_plan_is_drawn_anew_only_when_something_changes() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    let mesh = |rig: &mut Rig| rig.ed().plan_layer.as_ref().unwrap().mesh();
    let first = mesh(&mut rig);
    rig.step(3);
    assert!(std::sync::Arc::ptr_eq(&first, &mesh(&mut rig)));
    // Panning only moves it, by whole pixels.
    rig.ed().plan.center.x += 0.5;
    rig.step(1);
    let moved = mesh(&mut rig);
    assert_eq!(moved.vertices.len(), first.vertices.len());
    let by = moved.vertices[0].pos - first.vertices[0].pos;
    assert!(by.x < 0.0 && by.x.fract() == 0.0 && by.y == 0.0, "{by:?}");
    // A piece that goes away leaves the picture.
    let name = rig.ed().level.pieces[0].name().to_string();
    rig.ed().run(
        "Delete",
        vec![blockout_core::command::Command::Delete { names: vec![name] }],
    );
    rig.step(1);
    assert_ne!(mesh(&mut rig).vertices.len(), moved.vertices.len());
}

#[test]
fn a_hidden_blocker_is_not_clicked_in_the_views() {
    let mut level = Level::new("t", Preset::Fps);
    level.pieces.push(Piece::Block(Block {
        name: "clip".into(),
        role: Role::Blocker,
        ..Block::default()
    }));
    let Some(mut rig) = Rig::new(level, None) else {
        return;
    };
    let above = Vec3::new(0.0, 20.0, 0.0);
    let at = rig.plan(0.0, 0.0);
    rig.click(at);
    assert_eq!(rig.ed().selection, ["clip"]);
    assert!(rig.ed().piece_at_ray(above, Vec3::NEG_Y).is_some());
    rig.ed().selection.clear();
    rig.ed().hide_blockers = true;
    rig.click(at);
    assert!(rig.ed().selection.is_empty());
    assert!(rig.ed().piece_at_ray(above, Vec3::NEG_Y).is_none());
    // With many, they start hidden.
    let mut level = rig.ed().level.clone();
    assert!(!Editor::new(level.clone(), None).hide_blockers);
    for i in 0..21 {
        level.pieces.push(Piece::Block(Block {
            name: format!("clip_{i}"),
            role: Role::Blocker,
            ..Block::default()
        }));
    }
    assert!(Editor::new(level, None).hide_blockers);
}

#[test]
fn the_materials_button_and_f4_turn_materials_off_and_on_and_it_is_remembered() {
    let mut level = demo();
    level.materials.push(blockout_core::Material {
        name: "brick".into(),
        image: "textures/brick.png".into(),
        ..Default::default()
    });
    let Some(mut rig) = Rig::new(level, None) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    rig.frame.s.keep_settings(file.clone());
    assert!(rig.frame.s.settings.materials, "on until turned off");
    // The button is behind the tools: click along them until it answers.
    let rows = [36.0, 60.0].into_iter();
    let mut spots = rows.flat_map(|y| (0..W / 30).map(move |i| Pos2::new(i as f32 * 30.0, y)));
    while rig.frame.s.settings.materials {
        rig.click(spots.next().expect("a button in the toolbar"));
    }
    assert!(!Settings::load(&file).materials);
    rig.tap(Key::F4);
    assert!(Settings::load(&file).materials);
    rig.tap(Key::P);
    rig.tap(Key::F4);
    assert!(rig.frame.s.play.is_some(), "it works while playing too");
    assert!(!Settings::load(&file).materials);
}

#[test]
fn saving_a_level_elsewhere_takes_its_pictures_along() {
    let dir = tempfile::tempdir().unwrap();
    let mut level = demo();
    level.materials.push(blockout_core::Material {
        name: "brick".into(),
        image: "textures/brick.png".into(),
        ..Default::default()
    });
    let mut ed = Editor::new(level, None);
    ed.pictures
        .kept
        .insert("textures/brick.png".into(), b"a picture".to_vec());
    let to = |name: &str| dir.path().join(name).join("a.blockout.json");
    for name in ["first", "second"] {
        std::fs::create_dir(dir.path().join(name)).unwrap();
        ed.save_as(&to(name)).unwrap();
        let picture = to(name).with_file_name("textures").join("brick.png");
        assert_eq!(std::fs::read(picture).unwrap(), b"a picture");
    }
}

#[test]
fn lamps_light_play_mode_and_are_worked_out_again_after_a_change() {
    let Some(mut rig) = Rig::new(demo(), None) else {
        return;
    };
    rig.tap(Key::P);
    rig.frame.finish_light();
    assert!(rig.frame.lit.is_none(), "the demo has no lamps");
    rig.frame.stop_play();
    rig.ed().tool = Tool::Lamp;
    let at = rig.plan(0.0, 0.0);
    rig.click(at);
    let old_checks = rig.ed().checks_old;
    made(&mut rig, "lamp");
    assert_eq!(rig.ed().checks_old, old_checks);
    let play = |rig: &mut Rig| {
        rig.tap(Key::P);
        rig.frame.finish_light();
        rig.step(2);
        assert!(!rig.frame.s.lighting);
        let lit = rig.frame.lit.clone().expect("the level has light");
        rig.frame.stop_play();
        rig.step(1);
        lit
    };
    let first = play(&mut rig);
    assert!(std::sync::Arc::ptr_eq(&first, &play(&mut rig)), "kept");
    let name = rig.ed().selection[0].clone();
    rig.ed().select(Some(&name), false);
    rig.tap(Key::Delete);
    rig.tap(Key::P);
    assert!(rig.frame.lit.is_none(), "it went with the lamp");
}

/// Two blocks of 2 m in an empty level: "a" in the middle, "b" 6 m east.
fn two_blocks() -> Level {
    let mut level = Level::new("t", Preset::Fps);
    for (name, x) in [("a", 0.0), ("b", 6.0)] {
        level.pieces.push(Piece::Block(Block {
            name: name.into(),
            x,
            w: 2.0,
            h: 2.0,
            d: 2.0,
            ..Block::default()
        }));
    }
    level
}

impl Rig {
    /// Where a point of the level is in the 3D view.
    fn eye(&mut self, p: Vec3) -> Pos2 {
        let rect = self.frame.view3d.expect("the 3D view was drawn");
        let cam = crate::view3d::camera(&self.ed().orbit);
        let lens = crate::gizmo::Lens::Eye { cam, rect };
        lens.to_screen(p).expect("in front of the camera")
    }

    fn block(&mut self, name: &str) -> Block {
        match self.ed().level.get(name) {
            Some(Piece::Block(b)) => b.clone(),
            other => panic!("{name} is a block, not {other:?}"),
        }
    }

    fn undo(&mut self) {
        self.mods = Modifiers::COMMAND;
        self.tap(Key::Z);
        self.mods = Modifiers::NONE;
        self.step(1);
    }
}

/// How the mouse goes along a handle that is 78 points long.
const ON_HANDLE: f32 = 50.0;

#[test]
fn q_w_e_r_take_the_tools_in_hand_and_shift_r_draws_rooms() {
    let Some(mut rig) = Rig::new(two_blocks(), None) else {
        return;
    };
    for (key, tool) in [
        (Key::Q, Tool::Select),
        (Key::W, Tool::Move),
        (Key::E, Tool::Rotate),
        (Key::R, Tool::Scale),
    ] {
        rig.tap(key);
        assert_eq!(rig.ed().tool, tool);
    }
    rig.mods = Modifiers::SHIFT;
    rig.tap(Key::R);
    rig.mods = Modifiers::NONE;
    assert_eq!(rig.ed().tool, Tool::Room);
    rig.tap(Key::Escape);
    assert_eq!(rig.ed().tool, Tool::Scale, "back to the tool from before");
}

#[test]
fn an_arrow_moves_along_its_axis_only() {
    let Some(mut rig) = Rig::new(two_blocks(), None) else {
        return;
    };
    rig.ed().plan.scale = 60.0;
    rig.ed().select(Some("a"), false);
    rig.step(1);
    let from = rig.plan(0.0, 0.0) + vec2(ON_HANDLE, 0.0);
    // 2.1 m east and 1 m south.
    rig.drag(from, from + vec2(2.1 * 60.0, 60.0));
    assert_eq!(position(rig.ed(), "a"), [2.0, 0.0, 0.0]);
    assert_eq!(rig.ed().history.undo_label(), Some("Move a"));
}

#[test]
fn the_up_arrow_in_the_3d_view_lifts_a_piece() {
    let Some(mut rig) = Rig::new(two_blocks(), None) else {
        return;
    };
    rig.ed().layout = Layout::ThreeD;
    rig.ed().select(Some("a"), false);
    rig.step(2);
    let c = rig.eye(Vec3::new(0.0, 1.0, 0.0));
    let up = rig.eye(Vec3::new(0.0, 1.5, 0.0));
    let on = c + (up - c).normalized() * ON_HANDLE;
    let meter = rig.eye(Vec3::new(0.0, 2.0, 0.0)) - c;
    rig.drag(on, on + meter * 1.5);
    let [x, y, z] = position(rig.ed(), "a");
    assert_eq!((x, z), (0.0, 0.0));
    // A metre further up looks a little shorter.
    assert!((1.25..=2.0).contains(&y), "lifted {y} m");
}

#[test]
fn the_ring_turns_a_block_by_quarters() {
    let mut level = two_blocks();
    if let Piece::Block(b) = &mut level.pieces[0] {
        b.d = 4.0;
    }
    let Some(mut rig) = Rig::new(level, None) else {
        return;
    };
    rig.ed().select(Some("a"), false);
    rig.tap(Key::E);
    let c = rig.plan(0.0, 0.0);
    rig.drag(c + vec2(0.0, -78.0), c + vec2(78.0, 10.0));
    let b = rig.block("a");
    assert_eq!((b.x, b.z, b.w, b.d), (0.0, 0.0, 4.0, 2.0));
    rig.undo();
    assert_eq!(rig.block("a").d, 4.0);
}

#[test]
fn a_scale_bar_makes_one_side_larger_on_the_grid() {
    let Some(mut rig) = Rig::new(two_blocks(), None) else {
        return;
    };
    rig.ed().plan.scale = 60.0;
    rig.ed().select(Some("a"), false);
    rig.tap(Key::R);
    let from = rig.plan(0.0, 0.0) + vec2(0.0, ON_HANDLE);
    rig.drag(from, from + vec2(0.0, 0.55 * 60.0));
    let b = rig.block("a");
    // Both edges went half a metre.
    assert_eq!((b.w, b.h, b.d), (2.0, 2.0, 3.0));
    assert_eq!((b.x, b.y, b.z), (0.0, 0.0, 0.0));
}

#[test]
fn shift_and_a_drag_copies_and_ctrl_shift_d_goes_on_in_a_row() {
    let Some(mut rig) = Rig::new(two_blocks(), None) else {
        return;
    };
    let (from, to) = (rig.plan(0.0, 0.0), rig.plan(0.0, 3.0));
    rig.mods = Modifiers::SHIFT;
    rig.drag(from, to);
    rig.mods = Modifiers::NONE;
    rig.step(1);
    assert_eq!(rig.ed().level.pieces.len(), 3);
    assert_eq!(position(rig.ed(), "a"), [0.0; 3], "the first one stays");
    let copy = rig.ed().selection[0].clone();
    assert_eq!(position(rig.ed(), &copy), [0.0, 0.0, 3.0]);
    rig.mods = Modifiers::COMMAND | Modifiers::SHIFT;
    rig.tap(Key::D);
    rig.mods = Modifiers::NONE;
    rig.step(1);
    let copy = rig.ed().selection[0].clone();
    assert_eq!(position(rig.ed(), &copy), [0.0, 0.0, 6.0]);
    rig.undo();
    rig.undo();
    assert_eq!(rig.ed().level, two_blocks());
}

#[test]
fn a_box_selects_what_it_touches_in_both_views() {
    let Some(mut rig) = Rig::new(two_blocks(), None) else {
        return;
    };
    // So that there is room around the blocks.
    rig.ed().plan.scale = 30.0;
    rig.step(1);
    let (from, to) = (rig.plan(-3.0, -3.0), rig.plan(0.0, 0.0));
    rig.drag(from, to);
    assert_eq!(rig.ed().selection, ["a"]);
    // Shift adds.
    let (from, to) = (rig.plan(4.0, -3.0), rig.plan(6.0, 0.0));
    rig.mods = Modifiers::SHIFT;
    rig.drag(from, to);
    rig.mods = Modifiers::NONE;
    rig.step(1);
    assert_eq!(rig.ed().selection, ["a", "b"]);
    assert_eq!(rig.ed().level, two_blocks(), "nothing moved");
    rig.tap(Key::Escape);
    rig.ed().layout = Layout::ThreeD;
    rig.step(2);
    let rect = rig.frame.view3d.unwrap().shrink(5.0);
    rig.drag(rect.left_top(), rect.right_bottom());
    assert_eq!(rig.ed().selection, ["a", "b"]);
}

#[test]
fn a_box_inside_a_room_takes_the_things_in_it_and_not_the_room() {
    let mut level = two_blocks();
    level.pieces.push(Piece::Room(blockout_core::level::Room {
        name: "hall".into(),
        w: 20.0,
        d: 20.0,
        ..Default::default()
    }));
    let Some(mut rig) = Rig::new(level, None) else {
        return;
    };
    let (from, to) = (rig.plan(-4.0, -4.0), rig.plan(8.0, 4.0));
    rig.drag(from, to);
    assert_eq!(rig.ed().selection, ["a", "b"]);
    assert_eq!(position(rig.ed(), "hall"), [0.0; 3]);
}

#[test]
fn holding_v_snaps_to_corners_and_holding_x_leaves_the_grid() {
    let Some(mut rig) = Rig::new(two_blocks(), None) else {
        return;
    };
    // Off the grid, so only the corner explains where "a" ends up.
    rig.ed().run(
        "off",
        vec![blockout_core::Command::Move {
            names: vec!["b".into()],
            by: [0.1, 0.0, 0.1],
        }],
    );
    rig.ed().select(Some("a"), false);
    rig.step(1);
    // By its south-east part, to the south-west corner of "b".
    let (from, to) = (rig.plan(0.6, 0.6), rig.plan(5.0, 1.0));
    rig.key(Key::V, true);
    rig.drag(from, to);
    rig.key(Key::V, false);
    rig.step(1);
    let [x, y, z] = position(rig.ed(), "a");
    assert!(
        (x - 4.1).abs() < 0.001 && (z - 0.1).abs() < 0.001,
        "{x} {z}"
    );
    assert_eq!(y, 0.0);
    rig.undo();
    rig.step(1);
    let (from, to) = (rig.plan(0.6, 0.6), rig.plan(0.6, 2.7));
    rig.key(Key::X, true);
    rig.drag(from, to);
    rig.key(Key::X, false);
    rig.step(1);
    let z = position(rig.ed(), "a")[2];
    assert!((z - 2.1).abs() < 0.03, "{z}");
}

#[test]
fn escape_gives_up_a_drag() {
    let Some(mut rig) = Rig::new(two_blocks(), None) else {
        return;
    };
    let (from, to) = (rig.plan(0.0, 0.0), rig.plan(2.0, 2.0));
    rig.press(from);
    rig.events.push(Event::PointerMoved(from + vec2(12.0, 0.0)));
    rig.step(1);
    rig.events.push(Event::PointerMoved(to));
    rig.step(2);
    assert_ne!(position(rig.ed(), "a"), [0.0; 3]);
    rig.tap(Key::Escape);
    assert_eq!(rig.ed().level, two_blocks());
    rig.release(to);
    assert_eq!(rig.ed().level, two_blocks());
    assert!(!rig.ed().history.can_undo());
}

#[test]
fn a_click_on_the_shelf_takes_a_tool_and_a_second_one_puts_it_away() {
    let Some(mut rig) = Rig::new(two_blocks(), None) else {
        return;
    };
    // "Room" is the first of the second group, under two rows of tools.
    let view = rig.ed().plan_rect.unwrap();
    let at = view.left_top() + vec2(44.0, 30.0 + 4.0 + 2.0 * 17.0 + 2.0 * 49.0 + 25.0);
    rig.click(at);
    assert_eq!(rig.ed().tool, Tool::Room);
    rig.click(at);
    assert_eq!(rig.ed().tool, Tool::Move);
}

#[test]
fn tab_goes_to_the_corners_of_a_piece_and_back() {
    let Some(mut rig) = Rig::new(two_blocks(), None) else {
        return;
    };
    rig.tap(Key::Tab);
    assert_eq!(rig.ed().tool, Tool::Move, "nothing is selected");
    rig.ed().select(Some("a"), false);
    rig.tap(Key::E);
    rig.tap(Key::Tab);
    assert_eq!(rig.ed().tool, Tool::Corners);
    rig.step(2);
    // No button took the keyboard, so the keys still work.
    rig.tap(Key::Tab);
    assert_eq!(rig.ed().tool, Tool::Rotate);
    rig.tap(Key::Tab);
    let corner = rig.plan(1.0, 1.0);
    rig.click(corner);
    assert_eq!(rig.ed().corners.len(), 2, "the one below goes along");
    rig.tap(Key::Escape);
    assert!(rig.ed().corners.is_empty() && rig.ed().tool == Tool::Corners);
    rig.tap(Key::Escape);
    assert_eq!(rig.ed().tool, Tool::Rotate);
    assert_eq!(rig.ed().selection, ["a"]);
}

#[test]
fn dragging_a_corner_from_above_slants_a_block_as_one_undo_step() {
    let Some(mut rig) = Rig::new(two_blocks(), None) else {
        return;
    };
    rig.ed().select(Some("a"), false);
    rig.tap(Key::Tab);
    let (from, to) = (rig.plan(1.0, 1.0), rig.plan(2.0, 3.0));
    rig.drag(from, to);
    let Some(Piece::Brush(b)) = rig.ed().level.get("a").cloned() else {
        panic!("{:?}", rig.ed().level.get("a"));
    };
    let at = |x, z| {
        let mut all = b.corners().into_iter();
        all.any(|p| (p.x, p.z) == (x, z)) && b.points.len() == 8
    };
    assert!(at(2.0, 3.0) && at(-1.0, 1.0) && !at(1.0, 1.0), "{b:?}");
    assert_eq!(rig.ed().corners.len(), 2, "still chosen, to go on");
    // The arrow keys move them too.
    rig.tap(Key::ArrowRight);
    let grid = rig.ed().level.grid;
    let Some(Piece::Brush(b)) = rig.ed().level.get("a").cloned() else {
        unreachable!()
    };
    assert!(b.corners().iter().any(|p| p.x == 2.0 + grid));
    rig.undo();
    rig.undo();
    assert_eq!(rig.ed().level, two_blocks());
}

#[test]
fn the_dot_of_a_side_pushes_it_out_and_a_block_stays_a_block() {
    let Some(mut rig) = Rig::new(two_blocks(), None) else {
        return;
    };
    rig.ed().select(Some("a"), false);
    rig.tap(Key::Tab);
    let (from, to) = (rig.plan(1.0, 0.0), rig.plan(2.0, 0.6));
    rig.drag(from, to);
    let b = rig.block("a");
    assert_eq!((b.x, b.w, b.d), (0.5, 3.0, 2.0));
    // Its top, in the 3D view.
    rig.ed().layout = Layout::ThreeD;
    rig.step(2);
    let (from, to) = (
        rig.eye(Vec3::new(0.5, 2.0, 0.0)),
        rig.eye(Vec3::new(0.5, 3.0, 0.0)),
    );
    rig.drag(from, to);
    assert_eq!(rig.block("a").h, 3.0);
}

#[test]
fn the_corner_of_a_room_moves_two_walls() {
    let mut level = two_blocks();
    level.pieces.push(Piece::Room(blockout_core::level::Room {
        name: "hall".into(),
        w: 20.0,
        d: 20.0,
        ..Default::default()
    }));
    let Some(mut rig) = Rig::new(level, None) else {
        return;
    };
    rig.ed().select(Some("hall"), false);
    rig.tap(Key::Tab);
    let (from, to) = (rig.plan(10.0, 10.0), rig.plan(12.0, 11.0));
    rig.drag(from, to);
    let r = rig.ed().level.room("hall").unwrap().clone();
    assert_eq!((r.w, r.d, r.x, r.z), (22.0, 21.0, 1.0, 0.5));
}

#[test]
fn a_box_and_shift_choose_corners_and_v_snaps_them_together() {
    let Some(mut rig) = Rig::new(two_blocks(), None) else {
        return;
    };
    rig.ed().plan.scale = 30.0;
    rig.ed().select(Some("a"), false);
    rig.tap(Key::Tab);
    let (from, to) = (rig.plan(0.6, -2.0), rig.plan(1.6, 2.0));
    rig.drag(from, to);
    assert_eq!(rig.ed().corners.len(), 4, "all of the east side");
    assert_eq!(rig.ed().level, two_blocks());
    let corner = rig.plan(1.0, 1.0);
    rig.mods = Modifiers::SHIFT;
    rig.click(corner);
    rig.mods = Modifiers::NONE;
    rig.step(1);
    assert_eq!(rig.ed().corners.len(), 2, "shift takes one out");
    // Onto the next corner of the same block: a wedge.
    let (from, to) = (rig.plan(1.0, -1.0), rig.plan(1.1, 0.9));
    rig.key(Key::V, true);
    rig.drag(from, to);
    rig.key(Key::V, false);
    rig.step(1);
    let piece = rig.ed().level.get("a").unwrap().clone();
    assert_eq!(blockout_core::shape::sides(&piece).len(), 5);
}

#[test]
fn a_drag_that_would_make_a_dent_stops_and_says_why() {
    let Some(mut rig) = Rig::new(two_blocks(), None) else {
        return;
    };
    rig.ed().plan.scale = 60.0;
    rig.ed().select(Some("a"), false);
    rig.tap(Key::Tab);
    let (from, to) = (rig.plan(1.0, 1.0), rig.plan(-0.5, -0.5));
    rig.press(from);
    for t in [0.2, 1.0] {
        rig.events.push(Event::PointerMoved(from + (to - from) * t));
        rig.step(2);
    }
    let says = rig.ed().drag.as_ref().unwrap().says.clone();
    assert!(says.contains("dent"), "{says}");
    rig.release(to);
    let piece = rig.ed().level.get("a").unwrap().clone();
    assert!(
        blockout_core::shape::points(&piece)
            .iter()
            .all(|p| p.x + p.z > -2.1)
    );
}

#[test]
fn a_click_on_another_piece_goes_to_its_corners_and_delete_spares_the_piece() {
    let Some(mut rig) = Rig::new(two_blocks(), None) else {
        return;
    };
    rig.ed().select(Some("a"), false);
    rig.tap(Key::Tab);
    let corner = rig.plan(1.0, 1.0);
    rig.click(corner);
    rig.tap(Key::Delete);
    assert_eq!(
        rig.ed().level,
        two_blocks(),
        "a block needs all its corners"
    );
    let other = rig.plan(6.0, 0.4);
    rig.click(other);
    assert_eq!(rig.ed().selection, ["b"]);
    assert_eq!(rig.ed().tool, Tool::Corners);
    assert!(rig.ed().corners.is_empty());
}

#[test]
fn j_joins_two_rooms_as_one_undo_step_and_keeps_them_selected() {
    let mut level = Level::new("t", Preset::Fps);
    for (name, x) in [("a", 0.0), ("b", 8.0)] {
        level.pieces.push(Piece::Room(blockout_core::level::Room {
            name: name.into(),
            x,
            w: 8.0,
            d: 8.0,
            ..Default::default()
        }));
    }
    let Some(mut rig) = Rig::new(level.clone(), None) else {
        return;
    };
    let (a, b) = (rig.plan(0.0, 1.0), rig.plan(8.0, 1.0));
    rig.click(a);
    rig.tap(Key::J);
    assert_eq!(rig.ed().level, level, "one room is not enough");
    rig.mods = Modifiers::SHIFT;
    rig.click(b);
    rig.mods = Modifiers::NONE;
    rig.step(1);
    rig.tap(Key::J);
    assert_eq!(rig.ed().level.pieces.len(), 3);
    assert_eq!(rig.ed().selection, ["a", "b"]);
    rig.undo();
    assert_eq!(rig.ed().level, level);
}

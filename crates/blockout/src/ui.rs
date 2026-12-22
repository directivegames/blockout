//! The window's panels: menu, tools, piece list, properties, problems,
//! status bar, and the views in the middle. Play mode hides all of it but
//! a small display of speed, time and room.

use std::path::PathBuf;

use blockout_core::check::Severity;
use blockout_core::command::Command;
use blockout_core::level::{Dir, Level, MarkerType, Piece, Preset, Role};
use blockout_core::settings::Settings;
use dg_ui::egui_theme_button::{ThemeButton, ThemeEvent};
use dg_ui::egui_update::{UpdateEvent, UpdateStatus};
use egui::{Color32, RichText};
use glam::Vec3;
use serde_json::{Map, Value};

use crate::editor::{Editor, Layout, Tool};
use crate::menu_keys::MenuKeys;
use crate::perf::Perf;
use crate::play::{Keys, Play};
use crate::style;
use crate::tree::Tree;

/// Things the window itself must do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Quit,
    New,
    Open,
    /// Pick a Quake III Arena file and turn a level in it into ours.
    Import,
    /// Import this level of the file in [`Session::pick`], by its place in
    /// the list.
    Pick(usize),
    Save,
    SaveAs,
    Export,
    PlayFromStart,
    PlayFromCamera,
    StopPlay,
    /// Install the downloaded update and start it.
    RestartToUpdate,
    /// The answer to the question about unsaved changes.
    Answer(Answer),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Save,
    DontSave,
    Cancel,
}

/// What closes the open level, and so waits while its changes are unsaved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Then {
    Quit,
    New,
    Open,
    Import,
    OpenPath(PathBuf),
    /// Install the downloaded update, and open the level in it.
    Update,
}

/// The question about unsaved changes, while it is on screen.
pub struct Ask {
    pub then: Then,
    /// Not drawn yet: its first button takes the keyboard when it is.
    fresh: bool,
}

impl Ask {
    pub fn new(then: Then) -> Self {
        Self { then, fresh: true }
    }
}

/// A file with several levels in it, while the user picks one.
pub struct Pick {
    pub path: PathBuf,
    pub names: Vec<String>,
}

/// The open level and the play run, if one is going.
pub struct Session {
    pub ed: Editor,
    pub play: Option<Play>,
    /// Mouse movement since the last frame, while playing.
    pub look: (f32, f32),
    /// Esc has freed the mouse while playing.
    pub mouse_free: bool,
    /// The light of the lamps is being worked out.
    pub lighting: bool,
    /// The help window is open.
    pub help: bool,
    /// The question about unsaved changes. The app asks it here, not in a
    /// system message box: Windows shows such a box only when the window has
    /// nothing left to draw, and this one always draws the next frame.
    pub ask: Option<Ask>,
    /// The list of levels in a file, to pick one from.
    pub pick: Option<Pick>,
    /// The theme button in the status bar.
    pub themes: ThemeButton,
    /// The update offer at the left of the status bar. The window has one;
    /// tests and images do not.
    pub updates: Option<UpdateStatus>,
    pub settings: Settings,
    /// Where the settings are kept. The window has a file; tests and images
    /// do not.
    pub settings_file: Option<PathBuf>,
    pub perf: Perf,
    pub menu_keys: MenuKeys,
    /// The floors and pieces, at the left.
    pub tree: Tree,
}

impl Session {
    /// Reads the settings from `file`, and keeps them there from now on.
    pub fn keep_settings(&mut self, file: PathBuf) {
        self.settings = Settings::load(&file);
        self.settings_file = Some(file);
    }

    fn save_settings(&mut self) {
        if let Some(file) = &self.settings_file
            && let Err(e) = self.settings.save(file)
        {
            self.ed.say(format!("Could not save the settings: {e:#}"));
        }
    }

    /// Playing, and the mouse turns the player's head.
    pub fn holds_mouse(&self) -> bool {
        self.play.is_some() && !self.mouse_free
    }

    fn toggle_materials(&mut self) {
        self.settings.materials = !self.settings.materials;
        self.save_settings();
    }

    fn toggle_fps(&mut self) {
        self.settings.show_fps = !self.settings.show_fps;
        self.save_settings();
    }
}

pub struct Out {
    pub actions: Vec<Action>,
    /// Where the 3D view is, in points.
    pub view3d: Option<egui::Rect>,
}

pub fn draw(ui: &mut egui::Ui, s: &mut Session) -> Out {
    let mut out = Out {
        actions: Vec::new(),
        view3d: None,
    };
    if ui.input(|i| i.key_pressed(egui::Key::F4) && i.modifiers.is_none()) {
        s.toggle_materials();
    }
    if ui.input(|i| i.key_pressed(egui::Key::F3)) {
        s.toggle_fps();
    }
    let typing = ui.ctx().egui_wants_keyboard_input();
    // Tab is for the corners of a piece. While typing it goes on to the next
    // field, as ever.
    if s.play.is_none()
        && !typing
        && s.ed.drag.is_none()
        && ui.input(|i| i.key_pressed(egui::Key::Tab) && i.modifiers.is_none())
    {
        ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        s.ed.toggle_corners();
    }
    let other_way = !typing && ui.input(|i| i.key_down(egui::Key::X) && !i.modifiers.command);
    s.ed.snapping = s.ed.snap != other_way;
    if s.play.is_some() {
        let rect = ui.available_rect_before_wrap();
        play_ui(ui, s, &mut out);
        if s.settings.show_fps {
            s.perf.show(ui, rect);
        }
        return out;
    }
    // The open theme list has the keys, as has the question.
    let keys_on = s.ask.is_none() && s.pick.is_none() && !s.themes.is_open();
    // So does an open menu.
    if keys_on && !egui::Popup::is_any_open(ui.ctx()) {
        keys(ui, s, &mut out);
    }
    menu(ui, s, keys_on, &mut out);
    options_bar(ui, s);
    status_bar(ui, s, &mut out);
    problems_panel(ui, &mut s.ed);
    side_panel(ui, s);

    let rect = ui.available_rect_before_wrap();
    if s.ed.layout == Layout::Split {
        split_bar(ui, rect, s);
    }
    let ed = &mut s.ed;
    let (r3, mut rp) = match ed.layout {
        Layout::ThreeD => (Some(rect), None),
        Layout::Plan => (None, Some(rect)),
        Layout::Split => {
            let mid = split_at(rect, s.settings.split);
            (
                Some(egui::Rect::from_min_max(
                    rect.min,
                    egui::pos2(mid - BAR / 2.0, rect.max.y),
                )),
                Some(egui::Rect::from_min_max(
                    egui::pos2(mid + BAR / 2.0, rect.min.y),
                    rect.max,
                )),
            )
        }
    };
    // All floors from the side, under the plan, when there is more than one.
    let mut side = None;
    if let Some(r) = &mut rp
        && ed.floors.list().len() > 1
        && r.height() > crate::side_view::HEIGHT * 2.5
    {
        let (above, below) = r.split_top_bottom_at_y(r.bottom() - crate::side_view::HEIGHT);
        *r = above;
        side = Some(below);
    }
    if ed.frame_pending {
        ed.frame_pending = false;
        if let Some(r) = rp {
            // Without a 3D view the tools float over the plan.
            let covered = match r3 {
                Some(_) => 0.0,
                None => crate::shelf::covers(r, s.settings.tool_names),
            };
            crate::plan_view::frame(ed, r, covered);
        }
        crate::view3d::frame(ed);
    }
    // The views' titles make room for the banner; the views do not move.
    let banner = ed.checks_old.then(|| {
        let size = egui::vec2(rect.width(), BANNER);
        egui::Rect::from_min_size(rect.min, size)
    });
    let title = |r: egui::Rect| match banner {
        Some(b) => r.with_min_y(b.bottom()),
        None => r,
    };
    if let Some(r) = r3 {
        crate::view3d::interact(ui, r, ed);
        view_label(
            ui,
            title(r),
            "3D  ·  Alt+drag to turn the view, right-drag + WASD to fly, wheel to zoom",
        );
    }
    if let Some(r) = rp {
        crate::plan_view::show(ui, r, ed, s.settings.show_trails);
        let floor = match ed.floor_shown().map(|f| &ed.floors.list()[f]) {
            Some(f) => format!("{}, {} m", f.name, f.y),
            None => "all floors".into(),
        };
        view_label(
            ui,
            title(r),
            &format!("Plan  ·  {floor}  ·  north up, right-drag to pan, wheel to zoom"),
        );
    }
    if let Some(r) = side {
        crate::side_view::show(ui, r, ed);
        view_label(
            ui,
            r,
            "Side view, from the south  ·  click a floor to go to it",
        );
        let line = egui::Stroke::new(1.0, style::look(ui.ctx()).border);
        ui.painter().hline(r.x_range(), r.top(), line);
    }
    if let Some(b) = banner {
        not_built_banner(ui, b, ed);
    }
    // The tools float over the 3D view, or over the plan without one.
    let under = r3.or(rp).unwrap_or(rect);
    let shelf = crate::shelf::show(ui, title(under), &mut s.ed, s.settings.tool_names);
    if s.settings.show_fps {
        // In the corner beside the tools.
        s.perf.show(ui, under.with_min_x(shelf.right()));
    }
    out.view3d = r3;
    if s.help {
        help_window(ui, &mut s.help);
    }
    if let Some(ask) = &mut s.ask {
        ask_window(ui, ask, &mut out);
    }
    if let Some(pick) = &s.pick
        && !pick_window(ui, pick, &mut out)
    {
        s.pick = None;
    }
    out
}

/// The levels in a file, one button each. False once it is to close.
fn pick_window(ui: &egui::Ui, pick: &Pick, out: &mut Out) -> bool {
    let mut open = true;
    let modal = egui::Modal::new(egui::Id::unique("pick a level")).show(ui.ctx(), |ui| {
        ui.set_width(360.0);
        ui.heading("Which level?");
        let file = pick.path.file_name().unwrap_or_default();
        ui.label(format!(
            "{} has {} levels.",
            file.to_string_lossy(),
            pick.names.len()
        ));
        ui.add_space(8.0);
        egui::ScrollArea::vertical()
            .max_height(360.0)
            .show(ui, |ui| {
                for (i, name) in pick.names.iter().enumerate() {
                    let size = egui::vec2(ui.available_width(), 24.0);
                    if ui.add_sized(size, egui::Button::new(name)).clicked() {
                        out.actions.push(Action::Pick(i));
                    }
                }
            });
        ui.add_space(8.0);
        if ui.button("Cancel").clicked() {
            open = false;
        }
    });
    open && !modal.should_close()
}

/// How wide the bar between the views is, in points.
const BAR: f32 = 6.0;

/// Where the bar between the views is, for the 3D view's `share` of the
/// width. Neither view gets too narrow to use.
fn split_at(rect: egui::Rect, share: f32) -> f32 {
    let least = 160f32.min(rect.width() / 2.0);
    let x = rect.left() + rect.width() * share;
    x.clamp(rect.left() + least, rect.right() - least)
}

/// The bar between the 3D view and the plan view. Dragging it shares the
/// width out; a double click makes the two even again.
fn split_bar(ui: &egui::Ui, rect: egui::Rect, s: &mut Session) {
    let bar = |share| {
        let x = split_at(rect, share);
        egui::Rect::from_x_y_ranges(x - BAR / 2.0..=x + BAR / 2.0, rect.y_range())
    };
    let resp = ui
        .interact(
            bar(s.settings.split),
            egui::Id::unique("split bar"),
            egui::Sense::click_and_drag(),
        )
        .on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal);
    if resp.dragged()
        && let Some(p) = resp.interact_pointer_pos()
    {
        // Kept where the bar stops, so it does not lag on the way back.
        s.settings.split =
            (split_at(rect, (p.x - rect.left()) / rect.width()) - rect.left()) / rect.width();
    }
    if resp.double_clicked() {
        s.settings.split = Settings::default().split;
    }
    if resp.drag_stopped() || resp.double_clicked() {
        s.save_settings();
    }
    let look = style::look(ui.ctx());
    let color = if resp.hovered() || resp.dragged() {
        look.select
    } else {
        look.border
    };
    ui.painter().rect_filled(bar(s.settings.split), 0.0, color);
}

/// "Save the changes?", over everything else. Enter saves, Escape cancels.
fn ask_window(ui: &egui::Ui, ask: &mut Ask, out: &mut Out) {
    let mut answer = None;
    let modal = egui::Modal::new(egui::Id::unique("unsaved changes")).show(ui.ctx(), |ui| {
        ui.set_width(330.0);
        ui.heading("Save the changes to this level?");
        ui.add_space(4.0);
        ui.label("They are lost if you don't save them.");
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let save = ui.button("Save");
            if std::mem::take(&mut ask.fresh) {
                save.request_focus();
            }
            if save.clicked() {
                answer = Some(Answer::Save);
            }
            if ui.button("Don't save").clicked() {
                answer = Some(Answer::DontSave);
            }
            if ui.button("Cancel").clicked() {
                answer = Some(Answer::Cancel);
            }
        });
    });
    if answer.is_none() && modal.should_close() {
        answer = Some(Answer::Cancel);
    }
    out.actions.extend(answer.map(Action::Answer));
}

/// How high the banner is, in points.
const BANNER: f32 = 30.0;

/// Across the top of the views while the checks are out of date. A click
/// builds.
fn not_built_banner(ui: &egui::Ui, rect: egui::Rect, ed: &mut Editor) {
    let resp = ui
        .interact(rect, egui::Id::unique("not built"), egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    // The same in every theme: it has to catch the eye.
    let fill = if resp.hovered() {
        Color32::from_rgb(255, 196, 70)
    } else {
        Color32::from_rgb(245, 176, 40)
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, fill);
    let (title, more) = if ed.checks_are_slow() {
        ("Building…", "")
    } else {
        (
            "NOT BUILT",
            "    Press Ctrl+B or click here. The route, reach and problems are from before your changes.",
        )
    };
    let ink = Color32::from_rgb(40, 26, 0);
    let mut job = egui::text::LayoutJob::default();
    for (text, size) in [(title, 15.0), (more, 13.0)] {
        let font = egui::FontId::proportional(size);
        job.append(text, 0.0, egui::TextFormat::simple(font, ink));
    }
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 20.0);
    let text = painter.layout_job(job);
    painter.galley(rect.center() - text.size() / 2.0, text, ink);
    if resp.clicked() {
        ed.build_checks();
    }
}

fn view_label(ui: &egui::Ui, r: egui::Rect, text: &str) {
    let look = style::look(ui.ctx());
    let painter = ui.painter_at(r);
    // A narrow view gets the start of it.
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.into(),
        egui::FontId::proportional(12.0),
        look.text,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(r.width() - 16.0);
    let g = painter.layout_job(job);
    let at = r.left_top() + egui::vec2(8.0, 6.0);
    painter.rect_filled(
        egui::Rect::from_min_size(at - egui::vec2(5.0, 2.0), g.size() + egui::vec2(10.0, 4.0)),
        4.0,
        look.label,
    );
    painter.galley(at, g, look.text);
}

fn keys(ui: &mut egui::Ui, s: &mut Session, out: &mut Out) {
    let typing = ui.ctx().egui_wants_keyboard_input();
    let ed = &mut s.ed;
    if ed.drag.is_some() {
        // Half-way through a drag, only giving it up makes sense.
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            ed.cancel_drag();
        }
        return;
    }
    let (cmd, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
    let pressed = |k: egui::Key| ui.input(|i| i.key_pressed(k));
    if cmd {
        if pressed(egui::Key::Z) {
            if shift { ed.redo() } else { ed.undo() }
        }
        if pressed(egui::Key::Y) {
            ed.redo();
        }
        if pressed(egui::Key::S) {
            out.actions
                .push(if shift { Action::SaveAs } else { Action::Save });
        }
        if pressed(egui::Key::O) {
            out.actions.push(Action::Open);
        }
        if pressed(egui::Key::N) {
            out.actions.push(Action::New);
        }
        if pressed(egui::Key::B) {
            ed.build_checks();
        }
        if pressed(egui::Key::D) && !typing {
            if shift {
                ed.duplicate_again();
            } else {
                ed.duplicate_selection();
            }
        }
        if pressed(egui::Key::E) {
            out.actions.push(Action::Export);
        }
        return;
    }
    // Alt and a letter opens a menu.
    if typing || ed.drag3.is_some() || ui.input(|i| i.modifiers.alt) {
        return;
    }
    if pressed(egui::Key::Delete) || pressed(egui::Key::Backspace) {
        match ed.floor_shown() {
            // The tree is at a floor, not at a piece.
            Some(floor) if s.tree.focused && ed.selection.is_empty() => {
                ed.remove_floor(floor, false);
            }
            _ => ed.delete_selection(),
        }
    }
    if pressed(egui::Key::Escape) {
        if !ed.tool.is_hand() {
            ed.put_down();
        } else if !ed.corners.is_empty() {
            ed.corners.clear();
        } else if ed.tool == Tool::Corners {
            ed.toggle_corners();
        } else {
            ed.select(None, false);
        }
        s.tree.focused = false;
    }
    if pressed(egui::Key::J) {
        ed.join_rooms();
    }
    if pressed(egui::Key::F) {
        ed.frame_pending = true;
    }
    if pressed(egui::Key::P) {
        out.actions.push(if shift {
            Action::PlayFromCamera
        } else {
            Action::PlayFromStart
        });
    }
    if pressed(egui::Key::F1) {
        s.help = !s.help;
    }
    let step = if shift { 1.0 } else { ed.level.grid };
    let nudges = [
        (egui::Key::ArrowLeft, [-step, 0.0, 0.0]),
        (egui::Key::ArrowRight, [step, 0.0, 0.0]),
        (egui::Key::ArrowUp, [0.0, 0.0, -step]),
        (egui::Key::ArrowDown, [0.0, 0.0, step]),
        (egui::Key::PageUp, [0.0, step, 0.0]),
        (egui::Key::PageDown, [0.0, -step, 0.0]),
    ];
    if s.tree.focused {
        s.tree.keys(ui, ed);
    }
    for (k, by) in nudges {
        if pressed(k) {
            if s.tree.focused && by[1] == 0.0 {
                // The arrows walked the tree.
            } else if by[1] != 0.0 && (s.tree.focused || ed.selection.is_empty()) {
                ed.step_floor(if by[1] > 0.0 { 1 } else { -1 });
            } else {
                ed.nudge(by);
            }
        }
    }
    // With the right button down, W, E and Q fly.
    let flying = ui.input(|i| i.pointer.secondary_down());
    let tools = [
        (egui::Key::Q, Tool::Select),
        (egui::Key::W, Tool::Move),
        (egui::Key::E, Tool::Rotate),
        (egui::Key::R, if shift { Tool::Room } else { Tool::Scale }),
        (egui::Key::B, Tool::Block),
        (egui::Key::T, Tool::Stairs),
        (egui::Key::G, Tool::Ramp),
        (egui::Key::O, Tool::Opening),
    ];
    for (k, t) in tools {
        if pressed(k) && !flying {
            ed.pick(t);
        }
    }
    if pressed(egui::Key::OpenBracket) {
        ed.change_grid(0.5);
    }
    if pressed(egui::Key::CloseBracket) {
        ed.change_grid(2.0);
    }
    let layouts = [
        (egui::Key::Num1, Layout::Split),
        (egui::Key::Num2, Layout::ThreeD),
        (egui::Key::Num3, Layout::Plan),
    ];
    for (k, l) in layouts {
        if pressed(k) {
            ed.layout = l;
        }
    }
}

fn item(ui: &mut egui::Ui, nav: &mut MenuKeys, text: &str, keys: &str) -> bool {
    let button = ui.add(egui::Button::new(text).shortcut_text(keys));
    nav.item(ui, button).clicked()
}

fn menu(ui: &mut egui::Ui, s: &mut Session, keys_on: bool, out: &mut Out) {
    s.menu_keys.begin(ui, keys_on);
    let mut toggle_fps = false;
    let mut toggle_trails = false;
    let mut toggle_materials = false;
    let mut toggle_names = false;
    egui::Panel::top("menu")
        .frame(
            egui::Frame::new()
                .fill(style::look(ui.ctx()).title_bar)
                .inner_margin(egui::Margin::symmetric(6, 2)),
        )
        .show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                let ed = &mut s.ed;
                s.menu_keys.menu(ui, |ui, nav| {
                    let file = [
                        ("New", "Ctrl+N", Action::New),
                        ("Open…", "Ctrl+O", Action::Open),
                        ("Import Quake III level…", "", Action::Import),
                        ("Save", "Ctrl+S", Action::Save),
                        ("Save As…", "Ctrl+Shift+S", Action::SaveAs),
                        ("Export glTF…", "Ctrl+E", Action::Export),
                    ];
                    for (text, keys, a) in file {
                        if item(ui, nav, text, keys) {
                            out.actions.push(a);
                        }
                    }
                    ui.separator();
                    if item(ui, nav, "Quit", "Alt+F4") {
                        out.actions.push(Action::Quit);
                    }
                });
                s.menu_keys.menu(ui, |ui, nav| {
                    let undo = match ed.history.undo_label() {
                        Some(l) => format!("Undo {l}"),
                        None => "Undo".into(),
                    };
                    let undo = ui.add_enabled(
                        ed.history.can_undo(),
                        egui::Button::new(undo).shortcut_text("Ctrl+Z"),
                    );
                    if nav.item(ui, undo).clicked() {
                        ed.undo();
                    }
                    let redo = match ed.history.redo_label() {
                        Some(l) => format!("Redo {l}"),
                        None => "Redo".into(),
                    };
                    let redo = ui.add_enabled(
                        ed.history.can_redo(),
                        egui::Button::new(redo).shortcut_text("Ctrl+Y"),
                    );
                    if nav.item(ui, redo).clicked() {
                        ed.redo();
                    }
                    ui.separator();
                    if item(ui, nav, "Duplicate", "Ctrl+D") {
                        ed.duplicate_selection();
                    }
                    if item(ui, nav, "Duplicate Again", "Ctrl+Shift+D") {
                        ed.duplicate_again();
                    }
                    if item(ui, nav, "Join Rooms", "J") {
                        ed.join_rooms();
                    }
                    if item(ui, nav, "Delete", "Del") {
                        ed.delete_selection();
                    }
                    if item(ui, nav, "Select None", "Esc") {
                        ed.select(None, false);
                    }
                });
                s.menu_keys.menu(ui, |ui, nav| {
                    let layouts = [
                        (Layout::Split, "3D and plan  (1)"),
                        (Layout::ThreeD, "3D only  (2)"),
                        (Layout::Plan, "Plan only  (3)"),
                    ];
                    for (layout, text) in layouts {
                        let radio = ui.radio_value(&mut ed.layout, layout, text);
                        nav.item(ui, radio);
                    }
                    ui.separator();
                    if item(ui, nav, "Frame Selection", "F") {
                        ed.frame_pending = true;
                    }
                    let ceilings = ui.checkbox(&mut ed.hide_ceilings, "Hide ceilings");
                    let blockers = ui.checkbox(&mut ed.hide_blockers, "Hide blockers");
                    let reach =
                        ui.checkbox(&mut ed.show_reach, "Show where the player can't reach");
                    let changed = nav.item(ui, ceilings).changed()
                        | nav.item(ui, blockers).changed()
                        | nav.item(ui, reach).changed();
                    if changed {
                        ed.scene_version += 1;
                    }
                    let mut on = s.settings.tool_names;
                    let show = ui.checkbox(&mut on, "Show the names of tools");
                    toggle_names = nav.item(ui, show).changed();
                    let mut on = s.settings.materials;
                    let show = ui.checkbox(&mut on, "Show materials  (F4)");
                    toggle_materials = nav.item(ui, show).changed();
                    let mut on = s.settings.show_trails;
                    let show = ui.checkbox(&mut on, "Show play trails");
                    toggle_trails = nav.item(ui, show).changed();
                    let theme = ui.button("Theme…");
                    if nav.item(ui, theme).clicked() {
                        s.themes.toggle(ui.ctx());
                    }
                    let mut fps = s.settings.show_fps;
                    let show = ui.checkbox(&mut fps, "Show FPS  (F3)");
                    toggle_fps = nav.item(ui, show).changed();
                    ui.separator();
                    let clear = ui.button("Clear play trails");
                    if nav.item(ui, clear).clicked() {
                        ed.trails.clear();
                        ed.scene_version += 1;
                    }
                });
                s.menu_keys.menu(ui, |ui, nav| {
                    if item(ui, nav, "Build (check the level)", "Ctrl+B") {
                        ed.build_checks();
                    }
                    ui.separator();
                    if item(ui, nav, "Play from Start", "P") {
                        out.actions.push(Action::PlayFromStart);
                    }
                    if item(ui, nav, "Play from Camera", "Shift+P") {
                        out.actions.push(Action::PlayFromCamera);
                    }
                });
                s.menu_keys.menu(ui, |ui, nav| {
                    if item(ui, nav, "Keys and Mouse", "F1") {
                        s.help = true;
                    }
                    if let Some(updates) = &s.updates {
                        let check = ui.button("Check for Updates…");
                        if nav.item(ui, check).clicked() {
                            updates.check();
                        }
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    build_button(ui, ed);
                });
            });
        });
    if toggle_materials {
        s.toggle_materials();
    }
    if toggle_names {
        s.settings.tool_names = !s.settings.tool_names;
        s.save_settings();
    }
    if toggle_trails {
        s.settings.show_trails = !s.settings.show_trails;
        s.save_settings();
    }
    if toggle_fps {
        s.toggle_fps();
    }
}

/// Runs the checks. It stands out while what they found is out of date.
fn build_button(ui: &mut egui::Ui, ed: &mut Editor) {
    let look = style::look(ui.ctx());
    // The menu bar draws its buttons bare; this one should look like one.
    let mut button = egui::Button::new(RichText::new("Build").color(look.text))
        .fill(look.plan)
        .stroke(egui::Stroke::new(1.0, look.border));
    if ed.checks_old {
        button = egui::Button::new(RichText::new("Build").color(Color32::WHITE).strong())
            .fill(Color32::from_rgb(30, 100, 220));
    }
    let hint = "Check the level as it is now: where the player can go, the route and the problems (Ctrl+B).";
    let button = button.min_size(egui::vec2(56.0, 18.0));
    if ui.add(button).on_hover_text(hint).clicked() {
        ed.build_checks();
    }
    if ed.checks_are_slow() {
        ui.label(RichText::new("Building…").color(look.muted));
    }
}

/// Under the menu: the tool in hand, the grid, and what the views show.
fn options_bar(ui: &mut egui::Ui, s: &mut Session) {
    let mut toggle_materials = false;
    let materials = s.settings.materials;
    let ed = &mut s.ed;
    let look = style::look(ui.ctx());
    egui::Panel::top("tools")
        .frame(egui::Frame::new().fill(look.title_bar).inner_margin(egui::Margin::symmetric(8, 5)))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                grid_options(ui, ed);
                ui.separator();
                let some = !ed.level.materials.is_empty();
                let button = egui::Button::selectable(materials && some, "Materials");
                toggle_materials = ui
                    .add_enabled(some, button)
                    .on_hover_text("Draw the pieces with their materials, or in the plain colours of their roles (F4).")
                    .on_disabled_hover_text("This level has no materials.")
                    .clicked();
                ui.separator();
                let mut cut = ed.cut.is_some();
                if ui
                    .checkbox(&mut cut, "Cut plan at")
                    .on_hover_text("Show only what is below this height in the plan view, to see under a ledge or a bridge.")
                    .changed()
                {
                    let floor = ed.floor_shown().map_or(0.0, |f| ed.floors.list()[f].y);
                    ed.cut = cut.then_some(floor + 2.0);
                }
                if ed.floors.list().len() > 1 {
                    ui.checkbox(&mut ed.show_below, "Show the floor below")
                        .on_hover_text("Outline the floor below in the plan view.");
                }
                if let Some(c) = &mut ed.cut {
                    ui.add(egui::DragValue::new(c).speed(0.05).range(-50.0..=500.0).suffix(" m"));
                }
            });
        });
    if toggle_materials {
        s.toggle_materials();
    }
}

/// The grid that drags go by.
fn grid_options(ui: &mut egui::Ui, ed: &mut Editor) {
    ui.checkbox(&mut ed.snap, "Snap to grid").on_hover_text(
        "Move, scale and draw in steps of the grid, and turn in steps of 15°. \
         Hold X while you drag for the opposite. Hold V to snap to the corners of other pieces.",
    );
    let metres = |g: f32| format!("{g} m");
    egui::ComboBox::from_id_salt("grid step")
        .width(72.0)
        .selected_text(metres(ed.level.grid))
        .show_ui(ui, |ui| {
            for g in [0.125, 0.25, 0.5, 1.0, 2.0, 4.0] {
                if ui.selectable_label(ed.level.grid == g, metres(g)).clicked() {
                    ed.set_grid(g);
                }
            }
        })
        .response
        .on_hover_text("The step of the grid. [ and ] make it finer and coarser.");
}

fn status_bar(ui: &mut egui::Ui, s: &mut Session, out: &mut Out) {
    let look = style::look(ui.ctx());
    let ed = &mut s.ed;
    egui::Panel::bottom("status")
        .frame(
            egui::Frame::new()
                .fill(look.status_bar)
                .inner_margin(egui::Margin::symmetric(10, 3)),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(updates) = &s.updates {
                    let event = ui.scope(|ui| {
                        // A long failure leaves room for the level's state.
                        ui.set_max_width(ui.available_width() * 0.5);
                        updates.show(ui)
                    });
                    if event.inner == Some(UpdateEvent::Restart) {
                        out.actions.push(Action::RestartToUpdate);
                    }
                    ui.separator();
                }
                let r = &ed.report;
                let (e, w) = (r.errors(), r.warnings());
                let col = if ed.checks_old {
                    look.muted
                } else if e > 0 {
                    look.error
                } else if w > 0 {
                    look.warning
                } else {
                    look.good
                };
                ui.label(RichText::new(format!("{e} errors, {w} warnings")).color(col));
                let plain = if ed.checks_old { look.muted } else { look.text };
                let say = |ui: &mut egui::Ui, text: String| {
                    ui.label(RichText::new(text).color(plain));
                };
                say(ui, format!("reach {:.0}%", r.stats.reachable * 100.0));
                if let Some(route) = &r.route {
                    say(
                        ui,
                        format!(
                            "route {:.0} m, {:.1} s, {} jumps",
                            route.length, route.seconds, route.jumps
                        ),
                    );
                }
                if ed.checks_old {
                    ui.label(RichText::new("out of date").color(look.warning));
                }
                ui.separator();
                let text = match &ed.notice {
                    Some((t, at)) if at.elapsed().as_secs() < 6 => t.clone(),
                    _ => hint(ed),
                };
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(ThemeEvent::SaveFailed(text)) = s.themes.show(ui) {
                        ed.say(text);
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(text).color(look.muted)).truncate());
                    });
                });
            });
        });
}

/// How to use the tool in hand, and where new pieces go.
fn hint(ed: &Editor) -> String {
    let hint = ed.tool.hint();
    if ed.floors.list().len() < 2 {
        return hint.into();
    }
    match ed.floor_shown().map(|f| &ed.floors.list()[f]) {
        Some(f) if !ed.tool.is_hand() => {
            format!("{hint} It goes on {}, at {} m.", f.name, f.y)
        }
        Some(_) if ed.selection.is_empty() => {
            format!("{hint} Page Up and Page Down change floor.")
        }
        _ => hint.into(),
    }
}

fn problems_panel(ui: &mut egui::Ui, ed: &mut Editor) {
    let look = style::look(ui.ctx());
    egui::Panel::bottom("problems")
        .resizable(true)
        .default_size(130.0)
        .size_range(60.0..=400.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Problems");
                ui.label(
                    RichText::new("numbered as in the plan view; click one to select its pieces")
                        .color(look.muted),
                );
                if ed.checks_old {
                    let text = "from before your last changes: press Ctrl+B to build";
                    ui.label(RichText::new(text).color(look.warning));
                }
            });
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let col = |col| if ed.checks_old { look.muted } else { col };
                    if ed.report.problems.is_empty() {
                        ui.label(RichText::new("None found.").color(col(look.good)));
                    }
                    let mut pick: Option<Vec<String>> = None;
                    let mut place = None;
                    for (i, p) in ed.report.problems.iter().enumerate() {
                        let (now, sev) = match p.severity {
                            Severity::Error => (look.error, "error"),
                            Severity::Warning => (look.warning, "warning"),
                            Severity::Info => (look.info, "info"),
                        };
                        let text =
                            RichText::new(format!("{}. {sev} [{}]: {}", i + 1, p.check, p.message))
                                .color(col(now));
                        if ui.selectable_label(false, text).clicked() {
                            pick = Some(p.pieces.clone());
                            place = p.at;
                        }
                    }
                    let notes: Vec<_> = ed
                        .level
                        .pieces
                        .iter()
                        .filter_map(|p| match p {
                            Piece::Note(n) => Some(n.clone()),
                            _ => None,
                        })
                        .collect();
                    if !notes.is_empty() {
                        ui.separator();
                        ui.strong("Notes");
                        for n in notes {
                            let who = if n.author.is_empty() {
                                String::new()
                            } else {
                                format!(" ({})", n.author)
                            };
                            if ui
                                .selectable_label(
                                    ed.selection.contains(&n.name),
                                    format!("{}{who}: {}", n.name, n.text),
                                )
                                .clicked()
                            {
                                pick = Some(vec![n.name.clone()]);
                            }
                        }
                    }
                    if let Some(names) = pick {
                        ed.select_all(names);
                        if ed.selection.is_empty()
                            && let Some(at) = place
                            && ed.floor_shown().is_some()
                        {
                            ed.show_floor(Some(ed.floors.at(at[1])));
                        }
                        ed.frame_pending = true;
                    }
                });
        });
}

/// At the right: the level as a tree, and under it the settings of what is
/// selected there.
fn side_panel(ui: &mut egui::Ui, s: &mut Session) {
    egui::Panel::right("side")
        .resizable(true)
        .default_size(270.0)
        .size_range(220.0..=420.0)
        .show(ui, |ui| {
            s.tree.show(ui, &mut s.ed);
            let ed = &mut s.ed;
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    match ed.selection.as_slice() {
                        [] => level_properties(ui, ed),
                        [one] => {
                            let one = one.clone();
                            piece_properties(ui, ed, &one);
                        }
                        many => {
                            ui.strong(format!("{} pieces selected", many.len()));
                            ui.label("Drag or use the arrow keys to move them together.");
                            if ed.selected_rooms().len() > 1 {
                                let join = ui.button("Join rooms (J)");
                                let join = join.on_hover_text(
                                    "Opens the walls between rooms that touch, to make one space of them",
                                );
                                if join.clicked() {
                                    ed.join_rooms();
                                }
                            }
                            if ui.button("Duplicate").clicked() {
                                ed.duplicate_selection();
                            }
                            if ui.button("Delete").clicked() {
                                ed.delete_selection();
                            }
                        }
                    }
                });
        });
}

fn floor_properties(ui: &mut egui::Ui, ed: &mut Editor, i: usize) {
    let floor = ed.floors.list()[i].clone();
    let set = |to, y| Command::SetFloor {
        name: floor.name.clone(),
        to,
        y,
    };
    ui.strong("Floor");
    if let Some(to) = name_field(ui, "floor", &floor.name) {
        ed.seal();
        ed.run(
            &format!("Rename floor {} to {to}", floor.name),
            vec![set(Some(to), None)],
        );
        return;
    }
    let mut y = floor.y;
    ui.horizontal(|ui| {
        ui.label("Height");
        let field = egui::DragValue::new(&mut y)
            .speed(0.02)
            .max_decimals(2)
            .suffix(" m");
        let field = ui
            .add(field)
            .on_hover_text("Its pieces move up or down with it.");
        if field.changed() {
            ed.run(
                &format!("Change floor {} height", floor.name),
                vec![set(None, Some(y))],
            );
        }
    });
    ui.horizontal_wrapped(|ui| delete_floor_buttons(ui, ed, i));
}

/// Two ways to delete a floor, for the panel and for the tree's menu.
pub fn delete_floor_buttons(ui: &mut egui::Ui, ed: &mut Editor, floor: usize) {
    let n = ed.pieces_on(floor).len();
    let more = ed.floors.list().len() > 1;
    let only = "A level has at least one floor.";
    let button = |ui: &mut egui::Ui, text: String, hint: &str| {
        ui.add_enabled(more, egui::Button::new(text))
            .on_hover_text(hint)
            .on_disabled_hover_text(only)
            .clicked()
    };
    let keep = "Its pieces stay where they are, and count as on the floor below.";
    if button(ui, "Delete floor".into(), keep) {
        ed.remove_floor(floor, false);
    } else if n > 0
        && button(
            ui,
            format!("Delete floor and its {n} pieces"),
            "Everything on it goes too.",
        )
    {
        ed.remove_floor(floor, true);
    }
}

/// A field for the name of a thing. Gives the new name once, when the field
/// loses focus or Enter is pressed.
fn name_field(ui: &mut egui::Ui, what: &str, name: &str) -> Option<String> {
    let id = egui::Id::unique(("rename", what, name));
    let mut text: String = ui
        .data_mut(|d| d.get_temp(id))
        .unwrap_or_else(|| name.to_string());
    let resp = ui
        .horizontal(|ui| {
            ui.label("Name");
            ui.text_edit_singleline(&mut text)
        })
        .inner;
    if resp.changed() {
        ui.data_mut(|d| d.insert_temp(id, text.clone()));
    }
    if !resp.lost_focus() {
        return None;
    }
    ui.data_mut(|d| d.remove::<String>(id));
    let text = text.trim();
    (text != name && !text.is_empty()).then(|| text.to_string())
}

fn level_properties(ui: &mut egui::Ui, ed: &mut Editor) {
    let look = style::look(ui.ctx());
    if let Some(f) = ed.floor_shown() {
        floor_properties(ui, ed, f);
        ui.add_space(8.0);
    }
    ui.strong("Level");
    let mut name = ed.level.name.clone();
    ui.horizontal(|ui| {
        ui.label("Title");
        if ui.text_edit_singleline(&mut name).changed() {
            ed.run(
                "Rename level",
                vec![Command::Level {
                    name: Some(name.clone()),
                    grid: None,
                }],
            );
        }
    });
    let mut grid = ed.level.grid;
    ui.horizontal(|ui| {
        ui.label("Grid step");
        if ui
            .add(
                egui::DragValue::new(&mut grid)
                    .speed(0.01)
                    .range(0.05..=5.0)
                    .suffix(" m"),
            )
            .changed()
        {
            ed.run(
                "Change grid",
                vec![Command::Level {
                    name: None,
                    grid: Some(grid),
                }],
            );
        }
    });
    ui.add_space(8.0);
    ui.strong("Player");
    ui.horizontal(|ui| {
        ui.label("Preset");
        egui::ComboBox::from_id_salt("preset")
            .selected_text("choose…")
            .show_ui(ui, |ui| {
                for p in Preset::ALL {
                    if ui.button(p.label()).clicked() {
                        ed.seal();
                        ed.run(
                            &format!("Player preset {}", p.label()),
                            vec![Command::Player {
                                preset: Some(p),
                                fields: Map::new(),
                            }],
                        );
                    }
                }
            });
    });
    let player = serde_json::to_value(ed.level.player).unwrap_or_default();
    if let Value::Object(map) = player {
        egui::Grid::new("player").num_columns(2).show(ui, |ui| {
            for (k, v) in map {
                let Some(mut x) = v.as_f64().map(|x| x as f32) else {
                    continue;
                };
                ui.label(player_label(&k));
                if ui
                    .add(egui::DragValue::new(&mut x).speed(0.02).max_decimals(2))
                    .changed()
                {
                    let mut fields = Map::new();
                    fields.insert(k.clone(), x.into());
                    ed.run(
                        &format!("Player {k}"),
                        vec![Command::Player {
                            preset: None,
                            fields,
                        }],
                    );
                }
                ui.end_row();
            }
        });
    }
    ui.label(
        RichText::new(format!(
            "A running jump clears {:.1} m.",
            ed.level.player.jump_distance()
        ))
        .color(look.muted),
    );
    ui.add_space(8.0);
    ui.strong("Level size");
    let rooms = ed.level.pieces.iter().filter_map(|p| match p {
        Piece::Room(r) => Some(if r.floor { r.w * r.d } else { 0.0 }),
        _ => None,
    });
    let mut size = format!("{} pieces", ed.level.pieces.len());
    let n = rooms.clone().count();
    if n > 0 {
        let area = rooms.sum::<f32>();
        size += &format!(", {n} rooms, {area:.0} m² of room floor");
    }
    ui.label(size);
    ui.add_space(8.0);
    ui.label(RichText::new("Select a piece to change it.").color(look.muted));
}

fn player_label(k: &str) -> String {
    match k {
        "height" => "Height (m)".into(),
        "radius" => "Radius (m)".into(),
        "eye" => "Eye height (m)".into(),
        "walk" => "Walk speed (m/s)".into(),
        "run" => "Run speed (m/s)".into(),
        "jump" => "Jump height (m)".into(),
        "step" => "Step height (m)".into(),
        "slope" => "Steepest slope (°)".into(),
        "gravity" => "Gravity (m/s²)".into(),
        other => other.into(),
    }
}

/// Picks one material for a whole piece. Gives the field to change.
fn material_field(ui: &mut egui::Ui, level: &Level, piece: &Piece) -> Option<(String, Value)> {
    let curve = matches!(piece, Piece::Curve(_));
    let sides = matches!(piece, Piece::Block(_) | Piece::Ramp(_) | Piece::Brush(_));
    if level.materials.is_empty() || !(curve || sides) {
        return None;
    }
    const NONE: &str = "none";
    let mut on_it: Vec<&str> = piece.materials().collect();
    on_it.sort_unstable();
    on_it.dedup();
    let now = match on_it[..] {
        [] => NONE.to_string(),
        [one] => one.to_string(),
        _ => format!("{} materials", on_it.len()),
    };
    ui.label("Material");
    let mut pick = None;
    egui::ComboBox::from_id_salt(("material", piece.name()))
        .selected_text(&now)
        .show_ui(ui, |ui| {
            let names = level.materials.iter().map(|m| m.name.as_str());
            for name in std::iter::once(NONE).chain(names) {
                if ui.selectable_label(now == name, name).clicked() {
                    pick = Some(name);
                }
            }
        });
    ui.end_row();
    let name = pick.filter(|p| *p != now)?;
    let name = if name == NONE { "" } else { name };
    Some(if curve {
        ("material".into(), Value::from(name))
    } else if name.is_empty() {
        ("skins".into(), Value::Array(Vec::new()))
    } else {
        ("skins".into(), serde_json::json!([{ "material": name }]))
    })
}

/// The choices for a field that holds one of a few words.
fn choices(level: &Level, key: &str) -> Option<Vec<String>> {
    Some(match key {
        "role" => Role::ALL.iter().map(|r| r.name().to_string()).collect(),
        "up" | "side" => Dir::ALL.iter().map(|d| d.name().to_string()).collect(),
        "marker" => MarkerType::ALL
            .iter()
            .map(|m| m.name().to_string())
            .collect(),
        "room" => level
            .pieces
            .iter()
            .filter_map(|p| match p {
                Piece::Room(r) => Some(r.name.clone()),
                _ => None,
            })
            .collect(),
        _ => return None,
    })
}

fn field_label(key: &str) -> &str {
    match key {
        "x" => "x (east)",
        "y" => "y (up)",
        "z" => "z (south)",
        "w" => "Width (x)",
        "d" => "Depth (z)",
        "h" => "Height",
        "r" => "Radius",
        "wall" => "Wall thickness",
        "walls" => "Walls",
        "floor" => "Floor",
        "ceiling" => "Ceiling",
        "up" => "Climbs toward",
        "steps" => "Steps (0 = auto)",
        "side" => "Wall",
        "offset" => "Along the wall",
        "width" => "Width",
        "height" => "Height",
        "sill" => "Sill height",
        "facing" => "Facing (°)",
        "pitch" => "Pitch (°)",
        "role" => "Role",
        "marker" => "Type",
        "room" => "Room",
        "author" => "Author",
        "thick" => "Thickness",
        "points" => "Corners",
        "to_x" => "Goes to x (east)",
        "to_y" => "Goes to y (up)",
        "to_z" => "Goes to z (south)",
        "seconds" => "One way takes (s)",
        "color" => "Colour",
        "power" => "Brightness at 1 m",
        "beam" => "Beam (°, 0 = all around)",
        "wait" => "Waits (s)",
        other => other,
    }
}

fn piece_properties(ui: &mut egui::Ui, ed: &mut Editor, name: &str) {
    let look = style::look(ui.ctx());
    let Some(piece) = ed.level.get(name).cloned() else {
        return;
    };
    ui.horizontal(|ui| {
        ui.strong(piece.kind());
        if ui.small_button("Duplicate").clicked() {
            ed.duplicate_selection();
        }
        if ui.small_button("Delete").clicked() {
            ed.delete_selection();
        }
    });

    if let Some(to) = name_field(ui, "piece", name) {
        ed.seal();
        if ed.run(
            &format!("Rename {name}"),
            vec![Command::Rename {
                name: name.to_string(),
                to: to.clone(),
            }],
        ) {
            ed.selection = vec![to];
        }
    }

    let Ok(Value::Object(map)) = serde_json::to_value(&piece) else {
        return;
    };
    let mut set: Option<(String, Value)> = None;
    // Position first, then size, then the rest as the file has them.
    const ORDER: [&str; 10] = [
        "room", "side", "offset", "marker", "x", "y", "z", "w", "d", "h",
    ];
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort_by_key(|k| ORDER.iter().position(|o| o == k).unwrap_or(ORDER.len()));
    egui::Grid::new(("fields", name))
        .num_columns(2)
        .striped(true)
        .show(ui, |ui| {
            for k in keys {
                let v = &map[k];
                // How many points a row of a curve has is not for changing
                // without the points.
                let net = k == "width" && map.contains_key("points");
                let look = matches!(k.as_str(), "skins" | "material" | "uv");
                if k == "kind" || k == "name" || k == "text" || net || look {
                    continue;
                }
                ui.label(field_label(k));
                match v {
                    Value::Number(n) => {
                        let mut x = n.as_f64().unwrap_or(0.0) as f32;
                        let speed = if matches!(k.as_str(), "facing" | "pitch") {
                            1.0
                        } else {
                            0.05
                        };
                        let mut dv = egui::DragValue::new(&mut x).speed(speed).max_decimals(2);
                        if k == "power" {
                            dv = dv.speed(0.2).range(0.0..=1e5);
                        }
                        if k == "beam" {
                            dv = dv.speed(1.0).range(0.0..=180.0);
                        }
                        if k == "steps" {
                            dv = dv.speed(0.2).range(0.0..=200.0).max_decimals(0);
                        }
                        if ui.add(dv).changed() {
                            let v = if k == "steps" {
                                Value::from(x.round().max(0.0) as u32)
                            } else {
                                Value::from(x)
                            };
                            set = Some((k.clone(), v));
                        }
                    }
                    Value::Bool(b) => {
                        let mut b = *b;
                        if ui.checkbox(&mut b, "").changed() {
                            set = Some((k.clone(), Value::from(b)));
                        }
                    }
                    Value::String(s) => {
                        if let Some(options) = choices(&ed.level, k) {
                            let mut pick = s.clone();
                            egui::ComboBox::from_id_salt((name, k.as_str()))
                                .selected_text(pick.clone())
                                .show_ui(ui, |ui| {
                                    for o in options {
                                        ui.selectable_value(&mut pick, o.clone(), o);
                                    }
                                });
                            if &pick != s {
                                set = Some((k.clone(), Value::from(pick)));
                            }
                        } else {
                            let mut t = s.clone();
                            if ui.text_edit_singleline(&mut t).changed() {
                                set = Some((k.clone(), Value::from(t)));
                            }
                        }
                    }
                    Value::Array(list) if k == "color" => {
                        let mut c = [1.0; 3];
                        for (c, v) in c.iter_mut().zip(list) {
                            *c = v.as_f64().unwrap_or(1.0) as f32;
                        }
                        if ui.color_edit_button_rgb(&mut c).changed() {
                            let c = c.map(|v| (v * 1000.0).round() / 1000.0);
                            set = Some((k.clone(), Value::from(c.to_vec())));
                        }
                    }
                    Value::Array(list) => {
                        ui.label(list.len().to_string())
                            .on_hover_text("Drag the corners in the plan view.");
                    }
                    _ => {
                        ui.label(v.to_string());
                    }
                }
                ui.end_row();
            }
            if let Some(change) = material_field(ui, &ed.level, &piece) {
                set = Some(change);
            }
        });
    if let Some(Value::String(t)) = map.get("text") {
        ui.label("Text");
        let mut t = t.clone();
        if ui
            .add(egui::TextEdit::multiline(&mut t).desired_rows(4))
            .changed()
        {
            set = Some(("text".into(), Value::from(t)));
        }
    }
    if let Some((k, v)) = set {
        let mut fields = Map::new();
        fields.insert(k.clone(), v);
        ed.run(
            &format!("Change {name} {k}"),
            vec![Command::Set {
                name: name.to_string(),
                fields,
            }],
        );
    }

    // What the checks say about this piece.
    let mine: Vec<_> = ed
        .report
        .problems
        .iter()
        .enumerate()
        .filter(|(_, p)| p.pieces.iter().any(|n| n == name))
        .collect();
    if !mine.is_empty() {
        ui.add_space(6.0);
        ui.strong(if ed.checks_old {
            "Problems (out of date)"
        } else {
            "Problems"
        });
        for (i, p) in mine {
            let col = match p.severity {
                _ if ed.checks_old => look.muted,
                Severity::Error => look.error,
                Severity::Warning => look.warning,
                Severity::Info => look.info,
            };
            ui.label(RichText::new(format!("{}. {}", i + 1, p.message)).color(col));
        }
    }
}

fn help_window(ui: &mut egui::Ui, open: &mut bool) {
    egui::Window::new("Keys and mouse")
        .open(open)
        .collapsible(false)
        .resizable(false)
        .show(ui.ctx(), |ui| {
            egui::Grid::new("help")
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    let rows = [
                        ("Q W E R", "select, move, rotate, scale"),
                        ("Click", "select (Shift adds)"),
                        ("Drag from empty space or a floor", "draw a box to select"),
                        ("With W: drag a piece or an arrow", "move it"),
                        ("Shift+drag", "copy instead of move"),
                        ("Tab", "the corners and sides of a piece; Tab again: done"),
                        ("J", "join the selected rooms: open the wall between them"),
                        ("Hold V, hold X", "snap to corners, leave the grid"),
                        ("[ and ]", "a finer, a coarser grid"),
                        ("Esc while dragging", "put it back"),
                        ("Plan: drag a handle", "resize"),
                        ("Plan: right-drag or Alt+drag, wheel", "pan, zoom"),
                        ("3D: Alt+drag", "turn the view around"),
                        ("3D: right-drag + WASD/QE", "fly (Shift: faster)"),
                        ("3D: middle-drag", "pan"),
                        ("Arrows, PgUp/PgDn", "nudge by the grid (Shift: 1 m)"),
                        ("PgUp/PgDn, nothing selected", "go a floor up, down"),
                        ("In the tree: arrows", "walk it, open and close lines"),
                        ("In the tree: Enter", "frame what you are at"),
                        ("In the tree: Del, right-click", "delete a piece or a floor"),
                        ("Ctrl+B", "build: run the checks"),
                        (
                            "Shift+R, B T G O",
                            "draw a room; a block, stairs, a ramp, a door",
                        ),
                        ("1 2 3", "3D and plan, 3D only, plan only"),
                        (
                            "Drag the bar between the views",
                            "resize them (double-click: even)",
                        ),
                        ("F", "frame the selection"),
                        ("F3", "show or hide the FPS"),
                        ("F4", "turn materials on or off"),
                        (
                            "Ctrl+D, Ctrl+Shift+D",
                            "duplicate; again, as far as the last",
                        ),
                        ("Del", "delete"),
                        (
                            "Alt or F10, Alt+letter",
                            "open the menus (arrows, Enter, Esc)",
                        ),
                        ("Ctrl+Z, Ctrl+Y", "undo, redo"),
                        ("P, Shift+P", "play from the start, from the 3D camera"),
                        ("Playing: WASD, mouse", "move, look"),
                        ("Playing: Space, Shift, Ctrl", "jump, run, crouch"),
                        (
                            "Playing: F, V, M, L, N",
                            "fly, third person, map, light, drop a note",
                        ),
                        (
                            "Playing: Esc",
                            "free the mouse (Esc again or a click takes it back)",
                        ),
                        ("Playing: Ctrl+P", "stop playing"),
                    ];
                    for (k, v) in rows {
                        ui.strong(k);
                        ui.label(v);
                        ui.end_row();
                    }
                });
        });
}

fn play_ui(ui: &mut egui::Ui, s: &mut Session, out: &mut Out) {
    let rect = ui.available_rect_before_wrap();
    out.view3d = Some(rect);
    if ui.input(|i| i.key_pressed(egui::Key::M)) {
        s.settings.show_map = !s.settings.show_map;
        s.save_settings();
    }
    if ui.input(|i| i.key_pressed(egui::Key::L)) {
        s.settings.realistic = !s.settings.realistic;
        s.save_settings();
    }
    let (dt, keys, esc, stop, toggle_fly, toggle_view, note) = ui.input(|i| {
        let k = |a: egui::Key, b: egui::Key| (i.key_down(a) as i32 - i.key_down(b) as i32) as f32;
        (
            i.stable_dt,
            Keys {
                forward: k(egui::Key::W, egui::Key::S),
                right: k(egui::Key::D, egui::Key::A),
                up: (i.key_down(egui::Key::Space) as i32 - i.modifiers.ctrl as i32) as f32,
                run: i.modifiers.shift,
                jump: i.key_down(egui::Key::Space),
                crouch: i.modifiers.ctrl || i.key_down(egui::Key::C),
                look: (0.0, 0.0),
            },
            i.key_pressed(egui::Key::Escape),
            i.modifiers.command && i.key_pressed(egui::Key::P),
            i.key_pressed(egui::Key::F),
            i.key_pressed(egui::Key::V),
            i.key_pressed(egui::Key::N),
        )
    });
    if stop {
        out.actions.push(Action::StopPlay);
    }
    if esc {
        s.mouse_free = !s.mouse_free;
    }
    if s.mouse_free {
        let id = egui::Id::unique("play_view");
        if ui.interact(rect, id, egui::Sense::click()).clicked() {
            s.mouse_free = false;
        }
    }
    let mouse_free = s.mouse_free;
    let Some(play) = &mut s.play else { return };
    if toggle_fly {
        play.toggle_fly();
    }
    if toggle_view {
        play.toggle_view();
    }
    let keys = Keys {
        look: std::mem::take(&mut s.look),
        ..keys
    };
    play.update(dt, keys);
    if note {
        let feet = play.state().feet;
        let time = play.time;
        drop_note(&mut s.ed, feet, time);
        play.message = Some((
            "Note dropped: edit its text after playing".into(),
            play.time,
        ));
    }
    ui.ctx().request_repaint();

    // The display: speed, time, room; a crosshair; messages.
    let st = play.state();
    let speed = Vec3::new(st.velocity.x, 0.0, st.velocity.z).length();
    let mut lines = vec![format!("{:.1} s", play.time), format!("{speed:.1} m/s")];
    // Without rooms, everywhere is outside.
    if s.ed.report.stats.rooms > 0 {
        lines.push(play.room(&s.ed.level).unwrap_or("outside").to_string());
    }
    if play.fly {
        lines.push("flying".into());
    }
    if s.lighting {
        lines.push("lighting the lamps…".into());
    }
    if play.deaths > 0 {
        lines.push(format!("{} respawns", play.deaths));
    }
    let painter = ui.painter();
    let text = lines.join("   ·   ");
    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(16.0), Color32::WHITE);
    let at = rect.left_top() + egui::vec2(12.0, 12.0);
    painter.rect_filled(
        egui::Rect::from_min_size(at, galley.size() + egui::vec2(16.0, 10.0)),
        6.0,
        Color32::from_black_alpha(150),
    );
    painter.galley(at + egui::vec2(8.0, 5.0), galley, Color32::WHITE);
    if s.settings.show_map {
        crate::minimap::show(ui, rect, &s.ed, play);
    }
    if !play.third_person {
        let c = rect.center();
        let col = Color32::from_white_alpha(200);
        painter.line_segment(
            [c - egui::vec2(7.0, 0.0), c + egui::vec2(7.0, 0.0)],
            (1.5, col),
        );
        painter.line_segment(
            [c - egui::vec2(0.0, 7.0), c + egui::vec2(0.0, 7.0)],
            (1.5, col),
        );
    }
    if let Some((m, t)) = &play.message
        && play.time - t < 4.0
        && !mouse_free
    {
        let g = painter.layout_no_wrap(m.clone(), egui::FontId::proportional(20.0), Color32::WHITE);
        let at = egui::pos2(
            rect.center().x - g.size().x / 2.0,
            rect.top() + rect.height() * 0.22,
        );
        painter.rect_filled(
            egui::Rect::from_min_size(
                at - egui::vec2(12.0, 8.0),
                g.size() + egui::vec2(24.0, 16.0),
            ),
            8.0,
            Color32::from_black_alpha(150),
        );
        painter.galley(at, g, Color32::WHITE);
    }
    let hint = "WASD move · mouse look · Space jump · Shift run · Ctrl crouch · F fly · V view · M map · L light · F4 materials · N note · Esc free mouse · Ctrl+P stop";
    let g = painter.layout_no_wrap(
        hint.into(),
        egui::FontId::proportional(13.0),
        Color32::WHITE,
    );
    let at = egui::pos2(rect.center().x - g.size().x / 2.0, rect.bottom() - 30.0);
    painter.rect_filled(
        egui::Rect::from_min_size(
            at - egui::vec2(10.0, 5.0),
            g.size() + egui::vec2(20.0, 10.0),
        ),
        6.0,
        Color32::from_black_alpha(120),
    );
    painter.galley(at, g, Color32::WHITE);
    if mouse_free && paused_mouse(ui, rect) {
        out.actions.push(Action::StopPlay);
    }
}

/// Over the view while Esc has freed the mouse: how to go on, and the way
/// out. Gives whether the way out was clicked.
fn paused_mouse(ui: &mut egui::Ui, rect: egui::Rect) -> bool {
    let size = egui::vec2(250.0, 92.0);
    let at = egui::pos2(rect.center().x, rect.top() + rect.height() * 0.3);
    let card = egui::Rect::from_center_size(at, size);
    ui.painter()
        .rect_filled(card, 8.0, Color32::from_black_alpha(190));
    ui.painter().text(
        card.center_top() + egui::vec2(0.0, 24.0),
        egui::Align2::CENTER_CENTER,
        "Click the view or press Esc to go on",
        egui::FontId::proportional(15.0),
        Color32::WHITE,
    );
    let place = egui::Rect::from_center_size(
        card.center_bottom() - egui::vec2(0.0, 30.0),
        egui::vec2(190.0, 30.0),
    );
    ui.put(place, egui::Button::new("Stop playing  (Ctrl+P)"))
        .clicked()
}

fn drop_note(ed: &mut Editor, feet: Vec3, time: f32) {
    let piece = Piece::Note(blockout_core::level::Note {
        name: String::new(),
        x: blockout_core::level::snap(feet.x, 0.25),
        y: feet.y + 1.5,
        z: blockout_core::level::snap(feet.z, 0.25),
        text: format!("Note from play at {time:.1} s"),
        author: "playtest".into(),
    });
    ed.seal();
    ed.run(
        "Drop note",
        vec![Command::Add {
            piece,
            inside: None,
        }],
    );
}

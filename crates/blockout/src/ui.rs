//! The window's panels: menu, tools, piece list, properties, problems,
//! status bar, and the views in the middle. Play mode hides all of it but
//! a small display of speed, time and room.

use std::path::PathBuf;

use blockout_core::check::Severity;
use blockout_core::command::Command;
use blockout_core::level::{Dir, Level, MarkerType, Piece, Preset, Role};
use dg_ui::egui_theme_button::{ThemeButton, ThemeEvent};
use dg_ui::egui_update::{UpdateEvent, UpdateStatus};
use egui::{Color32, RichText};
use glam::Vec3;
use serde_json::{Map, Value};

use crate::editor::{Editor, Layout, Tool};
use crate::play::{Keys, Play};
use crate::style::{self, Look};

/// Things the window itself must do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Quit,
    New,
    Open,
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

/// The open level and the play run, if one is going.
pub struct Session {
    pub ed: Editor,
    pub play: Option<Play>,
    /// Mouse movement since the last frame, while playing.
    pub look: (f32, f32),
    /// The help window is open.
    pub help: bool,
    /// The question about unsaved changes. The app asks it here, not in a
    /// system message box: Windows shows such a box only when the window has
    /// nothing left to draw, and this one always draws the next frame.
    pub ask: Option<Ask>,
    /// The theme button in the status bar.
    pub themes: ThemeButton,
    /// The update offer at the left of the status bar. The window has one;
    /// tests and images do not.
    pub updates: Option<UpdateStatus>,
}

pub struct Out {
    pub actions: Vec<Action>,
    /// Where the 3D view is, in points.
    pub view3d: Option<egui::Rect>,
}

const TOOLS: [Tool; 14] = [
    Tool::Select,
    Tool::Room,
    Tool::Block,
    Tool::Ramp,
    Tool::Stairs,
    Tool::Pillar,
    Tool::Opening,
    Tool::Cut,
    Tool::Marker(MarkerType::Start),
    Tool::Marker(MarkerType::Goal),
    Tool::Marker(MarkerType::Checkpoint),
    Tool::Marker(MarkerType::Enemy),
    Tool::Marker(MarkerType::Pickup),
    Tool::Note,
];

pub fn draw(ui: &mut egui::Ui, s: &mut Session) -> Out {
    let mut out = Out {
        actions: Vec::new(),
        view3d: None,
    };
    if s.play.is_some() {
        play_ui(ui, s, &mut out);
        return out;
    }
    // The open theme list has the keys, as has the question.
    if s.ask.is_none() && !s.themes.is_open() {
        keys(ui, s, &mut out);
    }
    menu(ui, s, &mut out);
    toolbar(ui, &mut s.ed);
    status_bar(ui, s, &mut out);
    problems_panel(ui, &mut s.ed);
    pieces_panel(ui, &mut s.ed);
    properties_panel(ui, &mut s.ed);

    let look = style::look(ui.ctx());
    let rect = ui.available_rect_before_wrap();
    let ed = &mut s.ed;
    let (r3, rp) = match ed.layout {
        Layout::ThreeD => (Some(rect), None),
        Layout::Plan => (None, Some(rect)),
        Layout::Split => {
            let mid = rect.center().x;
            (
                Some(egui::Rect::from_min_max(
                    rect.min,
                    egui::pos2(mid - 1.0, rect.max.y),
                )),
                Some(egui::Rect::from_min_max(
                    egui::pos2(mid + 1.0, rect.min.y),
                    rect.max,
                )),
            )
        }
    };
    if ed.frame_pending {
        ed.frame_pending = false;
        if let Some(r) = rp {
            crate::plan_view::frame(ed, r);
        }
        crate::view3d::frame(ed);
    }
    if let Some(r) = r3 {
        crate::view3d::interact(ui, r, ed);
        view_label(
            ui,
            r,
            "3D  ·  drag to orbit or move, right-drag + WASD to fly, wheel to zoom",
        );
    }
    if let Some(r) = rp {
        crate::plan_view::show(ui, r, ed);
        view_label(ui, r, "Plan  ·  north up, right-drag to pan, wheel to zoom");
    }
    if ed.layout == Layout::Split {
        ui.painter().vline(
            rect.center().x,
            rect.y_range(),
            egui::Stroke::new(2.0, look.border),
        );
    }
    out.view3d = r3;
    if s.help {
        help_window(ui, &mut s.help);
    }
    if let Some(ask) = &mut s.ask {
        ask_window(ui, ask, &mut out);
    }
    out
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

fn view_label(ui: &egui::Ui, r: egui::Rect, text: &str) {
    let look = style::look(ui.ctx());
    let painter = ui.painter_at(r);
    let g = painter.layout_no_wrap(text.into(), egui::FontId::proportional(12.0), look.text);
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
        if pressed(egui::Key::D) && !typing {
            ed.duplicate_selection();
        }
        if pressed(egui::Key::E) {
            out.actions.push(Action::Export);
        }
        return;
    }
    if typing || ed.drag3.is_some() {
        return;
    }
    if pressed(egui::Key::Delete) || pressed(egui::Key::Backspace) {
        ed.delete_selection();
    }
    if pressed(egui::Key::Escape) {
        if ed.tool != Tool::Select {
            ed.tool = Tool::Select;
        } else {
            ed.select(None, false);
        }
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
    for (k, by) in nudges {
        if pressed(k) {
            ed.nudge(by);
        }
    }
    let tools = [
        (egui::Key::Q, Tool::Select),
        (egui::Key::R, Tool::Room),
        (egui::Key::B, Tool::Block),
        (egui::Key::T, Tool::Stairs),
        (egui::Key::G, Tool::Ramp),
        (egui::Key::O, Tool::Opening),
    ];
    for (k, t) in tools {
        if pressed(k) {
            ed.tool = t;
        }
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

fn item(ui: &mut egui::Ui, text: &str, keys: &str) -> bool {
    ui.add(egui::Button::new(text).shortcut_text(keys))
        .clicked()
}

fn menu(ui: &mut egui::Ui, s: &mut Session, out: &mut Out) {
    egui::Panel::top("menu")
        .frame(
            egui::Frame::new()
                .fill(style::look(ui.ctx()).title_bar)
                .inner_margin(egui::Margin::symmetric(6, 2)),
        )
        .show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                let ed = &mut s.ed;
                ui.menu_button("File", |ui| {
                    let file = [
                        ("New", "Ctrl+N", Action::New),
                        ("Open…", "Ctrl+O", Action::Open),
                        ("Save", "Ctrl+S", Action::Save),
                        ("Save As…", "Ctrl+Shift+S", Action::SaveAs),
                        ("Export glTF…", "Ctrl+E", Action::Export),
                    ];
                    for (text, keys, a) in file {
                        if item(ui, text, keys) {
                            out.actions.push(a);
                        }
                    }
                    ui.separator();
                    if item(ui, "Quit", "Alt+F4") {
                        out.actions.push(Action::Quit);
                    }
                });
                ui.menu_button("Edit", |ui| {
                    let undo = match ed.history.undo_label() {
                        Some(l) => format!("Undo {l}"),
                        None => "Undo".into(),
                    };
                    if ui
                        .add_enabled(
                            ed.history.can_undo(),
                            egui::Button::new(undo).shortcut_text("Ctrl+Z"),
                        )
                        .clicked()
                    {
                        ed.undo();
                    }
                    let redo = match ed.history.redo_label() {
                        Some(l) => format!("Redo {l}"),
                        None => "Redo".into(),
                    };
                    if ui
                        .add_enabled(
                            ed.history.can_redo(),
                            egui::Button::new(redo).shortcut_text("Ctrl+Y"),
                        )
                        .clicked()
                    {
                        ed.redo();
                    }
                    ui.separator();
                    if item(ui, "Duplicate", "Ctrl+D") {
                        ed.duplicate_selection();
                    }
                    if item(ui, "Delete", "Del") {
                        ed.delete_selection();
                    }
                    if item(ui, "Select None", "Esc") {
                        ed.select(None, false);
                    }
                });
                ui.menu_button("View", |ui| {
                    ui.radio_value(&mut ed.layout, Layout::Split, "3D and plan  (1)");
                    ui.radio_value(&mut ed.layout, Layout::ThreeD, "3D only  (2)");
                    ui.radio_value(&mut ed.layout, Layout::Plan, "Plan only  (3)");
                    ui.separator();
                    if item(ui, "Frame Selection", "F") {
                        ed.frame_pending = true;
                    }
                    if ui
                        .checkbox(&mut ed.hide_ceilings, "Hide ceilings")
                        .changed()
                        | ui.checkbox(&mut ed.show_reach, "Show where the player can't reach")
                            .changed()
                    {
                        ed.scene_version += 1;
                    }
                    if ui.button("Theme…").clicked() {
                        s.themes.toggle(ui.ctx());
                    }
                    ui.separator();
                    if ui.button("Clear play trails").clicked() {
                        ed.trails.clear();
                        ed.scene_version += 1;
                    }
                });
                ui.menu_button("Play", |ui| {
                    if item(ui, "Play from Start", "P") {
                        out.actions.push(Action::PlayFromStart);
                    }
                    if item(ui, "Play from Camera", "Shift+P") {
                        out.actions.push(Action::PlayFromCamera);
                    }
                });
                ui.menu_button("Help", |ui| {
                    if item(ui, "Keys and Mouse", "F1") {
                        s.help = true;
                    }
                    if let Some(updates) = &s.updates
                        && ui.button("Check for Updates…").clicked()
                    {
                        updates.check();
                    }
                });
            });
        });
}

fn toolbar(ui: &mut egui::Ui, ed: &mut Editor) {
    let look = style::look(ui.ctx());
    egui::Panel::top("tools")
        .frame(egui::Frame::new().fill(look.title_bar).inner_margin(egui::Margin::symmetric(8, 5)))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for t in TOOLS {
                    let on = ed.tool == t;
                    let text = RichText::new(t.label());
                    let text = match t {
                        Tool::Marker(m) => text.color(marker_color(m, look.dark)),
                        _ => text,
                    };
                    if ui.selectable_label(on, text).on_hover_text(t.hint()).clicked() {
                        ed.tool = t;
                    }
                    if matches!(t, Tool::Select | Tool::Cut) {
                        ui.separator();
                    }
                }
                ui.separator();
                let mut cut = ed.cut.is_some();
                if ui
                    .checkbox(&mut cut, "Cut plan at")
                    .on_hover_text("Show only what is below this height in the plan view, to see upper floors one at a time.")
                    .changed()
                {
                    ed.cut = cut.then_some(2.0);
                }
                if let Some(c) = &mut ed.cut {
                    ui.add(egui::DragValue::new(c).speed(0.05).range(-50.0..=500.0).suffix(" m"));
                }
            });
        });
}

/// The marker's colour as text: darker on a light theme, lighter on a dark
/// one.
fn marker_color(m: MarkerType, dark: bool) -> Color32 {
    let to = |v: f32| if dark { 90.0 + v * 165.0 } else { v * 200.0 };
    let [r, g, b] = m.color().map(|v| to(v) as u8);
    Color32::from_rgb(r, g, b)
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
                let col = if e > 0 {
                    look.error
                } else if w > 0 {
                    look.warning
                } else {
                    look.good
                };
                ui.label(RichText::new(format!("{e} errors, {w} warnings")).color(col));
                ui.label(format!("reach {:.0}%", r.stats.reachable * 100.0));
                if let Some(route) = &r.route {
                    ui.label(format!(
                        "route {:.0} m, {:.1} s, {} jumps",
                        route.length, route.seconds, route.jumps
                    ));
                }
                ui.separator();
                let text = match &ed.notice {
                    Some((t, at)) if at.elapsed().as_secs() < 6 => t.clone(),
                    _ => ed.tool.hint().to_string(),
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
            });
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if ed.report.problems.is_empty() {
                        ui.label(RichText::new("None found.").color(look.good));
                    }
                    let mut pick: Option<Vec<String>> = None;
                    for (i, p) in ed.report.problems.iter().enumerate() {
                        let (col, sev) = match p.severity {
                            Severity::Error => (look.error, "error"),
                            Severity::Warning => (look.warning, "warning"),
                            Severity::Info => (look.info, "info"),
                        };
                        let text =
                            RichText::new(format!("{}. {sev} [{}]: {}", i + 1, p.check, p.message))
                                .color(col);
                        if ui.selectable_label(false, text).clicked() {
                            pick = Some(p.pieces.clone());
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
                        ed.selection = names;
                        ed.scene_version += 1;
                        ed.frame_pending = true;
                    }
                });
        });
}

fn pieces_panel(ui: &mut egui::Ui, ed: &mut Editor) {
    let look = style::look(ui.ctx());
    egui::Panel::left("pieces")
        .resizable(true)
        .default_size(200.0)
        .size_range(150.0..=360.0)
        .show(ui, |ui| {
            ui.add_space(4.0);
            ui.strong(format!("Pieces ({})", ed.level.pieces.len()));
            ui.add_space(2.0);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // (name, add to the selection, frame it)
                    let mut click: Option<(String, bool, bool)> = None;
                    for p in &ed.level.pieces {
                        let name = p.name();
                        let on = ed.selection.iter().any(|s| s == name);
                        let indent = matches!(p, Piece::Opening(_));
                        let text = format!("{}{name}  ", if indent { "    " } else { "" });
                        let r = ui.selectable_label(
                            on,
                            RichText::new(text).append_small(p.kind(), &look, on),
                        );
                        if r.clicked() || r.double_clicked() {
                            let add = ui.input(|i| i.modifiers.shift || i.modifiers.command);
                            click = Some((
                                name.to_string(),
                                add && !r.double_clicked(),
                                r.double_clicked(),
                            ));
                        }
                    }
                    if let Some((name, add, frame)) = click {
                        if !(frame && ed.selection == [name.clone()]) {
                            ed.select(Some(&name), add);
                        }
                        if frame {
                            ed.frame_pending = true;
                        }
                    }
                });
        });
}

trait AppendSmall {
    fn append_small(self, small: &str, look: &Look, selected: bool) -> egui::WidgetText;
}

impl AppendSmall for RichText {
    fn append_small(self, small: &str, look: &Look, selected: bool) -> egui::WidgetText {
        let mut job = egui::text::LayoutJob::default();
        job.append(
            self.text(),
            0.0,
            egui::TextFormat {
                font_id: egui::FontId::proportional(14.0),
                color: look.text,
                ..Default::default()
            },
        );
        job.append(
            small,
            0.0,
            egui::TextFormat {
                font_id: egui::FontId::proportional(11.0),
                // Too faint on the colour of a selected row in some themes.
                color: if selected { look.text } else { look.muted },
                ..Default::default()
            },
        );
        job.into()
    }
}

fn properties_panel(ui: &mut egui::Ui, ed: &mut Editor) {
    egui::Panel::right("properties")
        .resizable(true)
        .default_size(260.0)
        .size_range(220.0..=420.0)
        .show(ui, |ui| {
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

fn level_properties(ui: &mut egui::Ui, ed: &mut Editor) {
    let look = style::look(ui.ctx());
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
    let st = &ed.report.stats;
    ui.label(format!(
        "{} pieces, {} rooms, {:.0} m² of room floor",
        st.pieces, st.rooms, st.floor_area
    ));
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

    // The name, renamed when the field loses focus or Enter is pressed.
    let id = egui::Id::unique(("rename", name));
    let mut text: String = ui
        .data_mut(|d| d.get_temp(id))
        .unwrap_or_else(|| name.to_string());
    let resp = ui.horizontal(|ui| {
        ui.label("Name");
        ui.text_edit_singleline(&mut text)
    });
    let resp = resp.inner;
    if resp.changed() {
        ui.data_mut(|d| d.insert_temp(id, text.clone()));
    }
    if resp.lost_focus() {
        ui.data_mut(|d| d.remove::<String>(id));
        if text != name && !text.trim().is_empty() {
            ed.seal();
            if ed.run(
                &format!("Rename {name}"),
                vec![Command::Rename {
                    name: name.to_string(),
                    to: text.trim().to_string(),
                }],
            ) {
                ed.selection = vec![text.trim().to_string()];
            }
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
                if k == "kind" || k == "name" || k == "text" {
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
                    _ => {
                        ui.label(v.to_string());
                    }
                }
                ui.end_row();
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
        ui.strong("Problems");
        for (i, p) in mine {
            let col = match p.severity {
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
                        ("Click", "select (Shift adds)"),
                        ("Drag a piece", "move it, on the grid"),
                        ("Plan: drag a handle", "resize"),
                        ("Plan: right-drag, wheel", "pan, zoom"),
                        ("3D: drag empty space", "orbit"),
                        ("3D: right-drag + WASD/QE", "fly (Shift: faster)"),
                        ("3D: middle-drag", "pan"),
                        ("Arrows, PgUp/PgDn", "nudge by the grid (Shift: 1 m)"),
                        (
                            "Q R B T G O",
                            "select, room, block, stairs, ramp, door tools",
                        ),
                        ("1 2 3", "3D and plan, 3D only, plan only"),
                        ("F", "frame the selection"),
                        ("Ctrl+D, Del", "duplicate, delete"),
                        ("Ctrl+Z, Ctrl+Y", "undo, redo"),
                        ("P, Shift+P", "play from the start, from the 3D camera"),
                        ("Playing: WASD, mouse", "move, look"),
                        ("Playing: Space, Shift, Ctrl", "jump, run, crouch"),
                        ("Playing: F, V, N", "fly, third person, drop a note"),
                        ("Playing: Esc", "back to editing"),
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
    let (dt, keys, esc, toggle_fly, toggle_view, note) = ui.input(|i| {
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
            i.key_pressed(egui::Key::F),
            i.key_pressed(egui::Key::V),
            i.key_pressed(egui::Key::N),
        )
    });
    if esc {
        out.actions.push(Action::StopPlay);
    }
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
    let room = play.room(&s.ed.level).unwrap_or("outside").to_string();
    let mut lines = vec![
        format!("{:.1} s", play.time),
        format!("{speed:.1} m/s"),
        room,
    ];
    if play.fly {
        lines.push("flying".into());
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
    let hint = "WASD move · mouse look · Space jump · Shift run · Ctrl crouch · F fly · V view · N note · Esc edit";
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
    ed.run("Drop note", vec![Command::Add { piece }]);
}

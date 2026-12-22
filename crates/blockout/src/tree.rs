//! The level as a tree, at the top right of the window: its floors, the pieces
//! on each, and the doors and windows of each room. It shows where you are
//! and goes where you click. After a click in it the arrow keys walk it.

use std::collections::HashSet;
use std::rc::Rc;

use blockout_core::level::Piece;
use egui::{Key, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};

use crate::editor::Editor;
use crate::icons::{self, Icon};
use crate::style;

/// What a line of the tree stands for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Node {
    AllFloors,
    /// By name.
    Floor(String),
    /// By name.
    Piece(String),
}

struct Row {
    node: Node,
    depth: usize,
    icon: Icon,
    /// At the right, muted.
    detail: String,
    /// Whether it has lines under it, and if so whether they show.
    open: Option<bool>,
}

#[derive(Default)]
pub struct Tree {
    /// Nodes whose lines underneath are hidden.
    closed: HashSet<Node>,
    /// The last click was in the tree, so the arrow keys are the tree's.
    pub focused: bool,
    /// Where the tree last scrolled to.
    seen: Option<Node>,
    /// Where the panel is.
    rect: Option<Rect>,
    /// The lines drawn last, with the level's version and the closed nodes
    /// they were made from.
    kept: Option<(u64, HashSet<Node>, Rc<[Row]>)>,
}

const ROW: f32 = 22.0;
const INDENT: f32 = 14.0;
/// The triangle that opens and closes a line.
const ARROW: f32 = 16.0;
const ICON: f32 = 13.0;

/// The line you are at: the piece selected last, or else the floor.
pub fn current(ed: &Editor) -> Node {
    if let Some(name) = ed.selection.last() {
        return Node::Piece(name.clone());
    }
    floor_node(ed)
}

fn floor_node(ed: &Editor) -> Node {
    ed.floor_shown().map_or(Node::AllFloors, |f| {
        Node::Floor(ed.floors.list()[f].name.clone())
    })
}

/// The node that `node` is under.
fn parent(ed: &Editor, node: &Node) -> Option<Node> {
    match node {
        Node::AllFloors => None,
        Node::Floor(_) => Some(Node::AllFloors),
        Node::Piece(name) => {
            let piece = ed.level.get(name)?;
            if let Piece::Opening(o) = piece {
                return Some(Node::Piece(o.room.clone()));
            }
            let floor = ed.floors.of_piece(&ed.level, piece);
            Some(Node::Floor(ed.floors.list()[floor].name.clone()))
        }
    }
}

impl Tree {
    /// The lines, made anew only when the level has changed.
    fn kept_rows(&mut self, ed: &Editor) -> Rc<[Row]> {
        if let Some((version, closed, rows)) = &self.kept
            && *version == ed.scene_version
            && *closed == self.closed
        {
            return rows.clone();
        }
        let rows: Rc<[Row]> = self.rows(ed).into();
        self.kept = Some((ed.scene_version, self.closed.clone(), rows.clone()));
        rows
    }

    /// The lines, from the top.
    fn rows(&self, ed: &Editor) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut add = |node: Node, depth, icon, detail, has_more: bool| {
            let open = !self.closed.contains(&node);
            rows.push(Row {
                node,
                depth,
                icon,
                detail,
                open: has_more.then_some(open),
            });
            has_more && open
        };
        let pieces = &ed.level.pieces;
        let all = String::new();
        if !add(Node::AllFloors, 0, Icon::Floors, all, true) {
            return rows;
        }
        for (i, floor) in ed.floors.list().iter().enumerate().rev() {
            // Doors and windows come under their room.
            let on_it: Vec<&Piece> = pieces
                .iter()
                .filter(|p| !matches!(p, Piece::Opening(_)))
                .filter(|p| ed.floors.of_piece(&ed.level, p) == i)
                .collect();
            let node = Node::Floor(floor.name.clone());
            let height = format!("{} m", floor.y);
            if !add(node, 1, Icon::Floor, height, !on_it.is_empty()) {
                continue;
            }
            for p in on_it {
                let openings: Vec<&Piece> = match p {
                    Piece::Room(r) => pieces
                        .iter()
                        .filter(|p| matches!(p, Piece::Opening(o) if o.room == r.name))
                        .collect(),
                    _ => Vec::new(),
                };
                let icon = Icon::of(&ed.level, p);
                let node = Node::Piece(p.name().into());
                if !add(node, 2, icon, String::new(), !openings.is_empty()) {
                    continue;
                }
                for o in openings {
                    let icon = Icon::of(&ed.level, o);
                    add(Node::Piece(o.name().into()), 3, icon, String::new(), false);
                }
            }
        }
        rows
    }

    /// Opens everything `node` is under.
    fn reveal(&mut self, ed: &Editor, node: &Node) {
        let mut up = parent(ed, node);
        while let Some(n) = up {
            self.closed.remove(&n);
            up = parent(ed, &n);
        }
    }

    /// The arrow keys, Home, End and Enter, while the tree has them.
    pub fn keys(&mut self, ui: &egui::Ui, ed: &mut Editor) {
        let rows = self.rows(ed);
        let here = current(ed);
        let Some(i) = rows.iter().position(|r| r.node == here) else {
            return;
        };
        let pressed = |k| ui.input(|input| input.key_pressed(k));
        let row = &rows[i];
        let mut to = None;
        if pressed(Key::ArrowUp) {
            to = i.checked_sub(1);
        } else if pressed(Key::ArrowDown) {
            to = Some(i + 1);
        } else if pressed(Key::Home) {
            to = Some(0);
        } else if pressed(Key::End) {
            to = Some(rows.len() - 1);
        } else if pressed(Key::ArrowRight) {
            match row.open {
                Some(false) => {
                    self.closed.remove(&here);
                }
                Some(true) => to = Some(i + 1),
                None => {}
            }
        } else if pressed(Key::ArrowLeft) {
            if row.open == Some(true) {
                self.closed.insert(here);
            } else if let Some(up) = parent(ed, &here) {
                go(ed, &up, false);
            }
        } else if pressed(Key::Enter) {
            ed.frame_pending = true;
        }
        if let Some(row) = to.and_then(|to| rows.get(to)) {
            go(ed, &row.node, false);
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, ed: &mut Editor) {
        // The settings of what is selected keep some room under it.
        let most = (ui.available_height() - 120.0).max(120.0);
        let panel = egui::Panel::top("pieces")
            .resizable(true)
            .default_size(ui.available_height() * 0.5)
            .size_range(100.0..=most)
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.strong("Level");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.menu_button("+ Floor", |ui| {
                            if ui.button("On top").clicked() {
                                ed.add_floor(None);
                            }
                            if ui.button("Underneath (basement)").clicked() {
                                ed.add_floor(Some(ed.floors.next_down()));
                            }
                        });
                    });
                });
                ui.add_space(2.0);
                self.lines(ui, ed);
            });
        let rect = panel.response.rect;
        self.rect = Some(rect);
        // The keys belong to whatever was clicked last.
        let press = ui.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()));
        if let Some(at) = press.flatten() {
            self.focused = rect.contains(at);
        }
    }

    fn lines(&mut self, ui: &mut egui::Ui, ed: &mut Editor) {
        let here = current(ed);
        // Selected or gone to somewhere else: bring its line on screen.
        let moved = self.seen.as_ref() != Some(&here);
        if moved {
            self.reveal(ed, &here);
            self.seen = Some(here.clone());
        }
        let floor = floor_node(ed);
        let mut click = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, view| {
                // Only the lines on screen: a large level has thousands.
                let rows = self.kept_rows(ed);
                ui.set_height(rows.len() as f32 * ROW);
                let all = ui.max_rect();
                let place = |i: usize| {
                    let at = pos2(all.left(), all.top() + i as f32 * ROW);
                    Rect::from_min_size(at, vec2(all.width(), ROW))
                };
                if moved && let Some(i) = rows.iter().position(|r| r.node == here) {
                    ui.scroll_to_rect(place(i), None);
                }
                let first = (view.top() / ROW) as usize;
                let last = (view.bottom() / ROW).ceil() as usize;
                let on_screen = rows.iter().enumerate().skip(first);
                for (i, row) in on_screen.take(last.saturating_sub(first)) {
                    let selected = match &row.node {
                        Node::Piece(name) => ed.selection.contains(name),
                        node => *node == here,
                    };
                    let look = Highlight {
                        selected,
                        around: row.node == floor,
                        keys: self.focused && row.node == here,
                    };
                    let (resp, arrow) = line(ui, place(i), row, look);
                    if resp.secondary_clicked() {
                        let picked =
                            matches!(&row.node, Node::Piece(n) if ed.selection.contains(n));
                        if !picked {
                            go(ed, &row.node, false);
                        }
                    }
                    if row.node != Node::AllFloors {
                        resp.context_menu(|ui| menu(ui, ed, &row.node));
                    }
                    if !(resp.clicked() || resp.double_clicked()) {
                        continue;
                    }
                    let on_arrow = resp
                        .interact_pointer_pos()
                        .is_some_and(|p| p.x >= arrow.left() && p.x < arrow.right());
                    click = Some((row.node.clone(), row.open, on_arrow, resp.double_clicked()));
                }
            });
        let Some((node, open, on_arrow, twice)) = click else {
            return;
        };
        match open {
            Some(true) if on_arrow => {
                self.closed.insert(node);
            }
            Some(false) if on_arrow => {
                self.closed.remove(&node);
            }
            _ => {
                let add = ui.input(|i| i.modifiers.shift || i.modifiers.command);
                if twice {
                    go(ed, &node, false);
                    ed.frame_pending = true;
                } else {
                    go(ed, &node, add);
                }
            }
        }
    }
}

/// Selects a piece, and so shows its floor; or shows a floor, or all.
fn go(ed: &mut Editor, node: &Node, add: bool) {
    match node {
        Node::Piece(name) => ed.select(Some(name), add),
        Node::Floor(name) => {
            let floor = ed.floors.find(name);
            ed.select(None, false);
            ed.show_floor(floor);
        }
        Node::AllFloors => {
            ed.select(None, false);
            ed.show_floor(None);
        }
    }
}

/// The menu on a right click.
fn menu(ui: &mut egui::Ui, ed: &mut Editor, node: &Node) {
    if ui.button("Frame").clicked() {
        ed.frame_pending = true;
    }
    match node {
        Node::AllFloors => {}
        Node::Floor(name) => {
            if let Some(floor) = ed.floors.find(name) {
                crate::ui::delete_floor_buttons(ui, ed, floor);
            }
        }
        Node::Piece(_) => {
            if ui.button("Duplicate").clicked() {
                ed.duplicate_selection();
            }
            if ui.button("Delete").clicked() {
                ed.delete_selection();
            }
        }
    }
}

struct Highlight {
    selected: bool,
    /// The floor on screen, which the selected piece is on.
    around: bool,
    /// The arrow keys start from here.
    keys: bool,
}

/// Draws one line over the whole width. Gives its triangle's place too.
fn line(ui: &mut egui::Ui, rect: Rect, row: &Row, light: Highlight) -> (egui::Response, Rect) {
    let look = style::look(ui.ctx());
    let resp = ui.interact(rect, ui.scope_id().with(&row.node), Sense::click());
    let name = match &row.node {
        Node::AllFloors => "Floors",
        Node::Floor(name) | Node::Piece(name) => name,
    };
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::TreeItem, true, light.selected, name)
    });
    let left = rect.left() + 2.0 + row.depth as f32 * INDENT;
    let arrow = Rect::from_min_size(pos2(left, rect.top()), vec2(ARROW, ROW));
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    if light.selected {
        painter.rect_filled(rect, 4.0, visuals.selection.bg_fill);
    } else if resp.hovered() {
        painter.rect_filled(rect, 4.0, look.text.gamma_multiply(0.07));
    }
    if light.keys {
        let edge = Stroke::new(1.0, look.select);
        painter.rect_stroke(rect, 4.0, edge, StrokeKind::Inside);
    }
    if let Some(open) = row.open {
        let c = arrow.center();
        let tri = |list: [Vec2; 3]| -> Vec<Pos2> { list.map(|d| c + d).to_vec() };
        let points = if open {
            tri([vec2(-4.0, -2.0), vec2(4.0, -2.0), vec2(0.0, 3.0)])
        } else {
            tri([vec2(-2.0, -4.0), vec2(3.0, 0.0), vec2(-2.0, 4.0)])
        };
        painter.add(egui::Shape::convex_polygon(
            points,
            look.muted,
            Stroke::NONE,
        ));
    }
    let square = Rect::from_center_size(
        pos2(arrow.right() + 2.0 + ICON / 2.0, rect.center().y),
        Vec2::splat(ICON),
    );
    icons::paint(&painter, square, row.icon, &look);

    let detail = painter.layout_no_wrap(
        row.detail.clone(),
        egui::FontId::proportional(11.0),
        if light.selected {
            look.text
        } else {
            look.muted
        },
    );
    let end = rect.right() - 6.0 - detail.size().x;
    let at = pos2(end, rect.center().y - detail.size().y / 2.0);
    painter.galley(at, detail, look.muted);

    let start = square.right() + 6.0;
    let mut text = RichText::new(name).size(14.0).color(look.text);
    if light.around {
        text = text.strong().underline();
    }
    let text = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        (end - start - 6.0).max(10.0),
        egui::TextStyle::Body,
    );
    let at = pos2(start, rect.center().y - text.size().y / 2.0);
    painter.galley(at, text, look.text);
    (resp, arrow)
}

#[cfg(test)]
impl Tree {
    /// The names on screen, indented as in the tree.
    pub fn text(&self, ed: &Editor) -> Vec<String> {
        let name = |r: &Row| match &r.node {
            Node::AllFloors => "Floors".to_string(),
            Node::Floor(n) | Node::Piece(n) => n.clone(),
        };
        let line = |r: &Row| format!("{}{}", "  ".repeat(r.depth), name(r));
        self.rows(ed).iter().map(line).collect()
    }

    /// Where the panel is on screen.
    pub fn place(&self) -> Rect {
        self.rect.expect("the tree was drawn")
    }
}

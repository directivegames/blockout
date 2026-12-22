//! The tool shelf, which floats over the 3D view: every tool as a picture of what it does, with
//! its name and its key, in groups.

use blockout_core::level::MarkerType;
use egui::{Align2, FontId, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};

use crate::editor::{Editor, Tool};
use crate::style;
use crate::tool_icons;

const GROUPS: [(&str, &[Tool]); 4] = [
    (
        "Edit",
        &[
            Tool::Select,
            Tool::Move,
            Tool::Rotate,
            Tool::Scale,
            Tool::Corners,
        ],
    ),
    (
        "Build",
        &[
            Tool::Room,
            Tool::Opening,
            Tool::Block,
            Tool::Ramp,
            Tool::Stairs,
            Tool::Pillar,
            Tool::Cut,
            Tool::Brush,
            Tool::Curve,
            Tool::Lamp,
        ],
    ),
    ("Travel", &[Tool::Lift, Tool::JumpPad, Tool::Teleporter]),
    (
        "Mark",
        &[
            Tool::Marker(MarkerType::Start),
            Tool::Marker(MarkerType::Goal),
            Tool::Marker(MarkerType::Checkpoint),
            Tool::Marker(MarkerType::Spawn),
            Tool::Marker(MarkerType::Enemy),
            Tool::Marker(MarkerType::Pickup),
            Tool::Marker(MarkerType::Camera),
            Tool::Note,
        ],
    ),
];

/// Every tool, in the order of the shelf.
pub fn tools() -> impl Iterator<Item = Tool> {
    GROUPS.iter().flat_map(|(_, tools)| tools.iter().copied())
}

/// The space between two tools.
const GAP: f32 = 2.0;

/// How large the field of one tool is.
fn field(names: bool) -> Vec2 {
    if names {
        Vec2::new(60.0, 47.0)
    } else {
        Vec2::new(36.0, 34.0)
    }
}

/// How high the title of a group is.
const TITLE: f32 = 15.0;

/// Between the shelf and the edges of its view.
const EDGE: f32 = 8.0;
/// Above the shelf, for the title of the view.
const ABOVE: f32 = 30.0;
/// Around the tools, to the left and right together.
const SIDES: f32 = 14.0;

/// How high the tools can be in `view` before they scroll.
fn height(view: Rect) -> f32 {
    (view.height() - ABOVE - 16.0).max(60.0)
}

/// How much of the left of `view` the shelf takes.
pub fn covers(view: Rect, names: bool) -> f32 {
    let size = field(names);
    let columns = columns(size, Vec2::new(view.width(), height(view)));
    EDGE + SIDES + wide(size, columns)
}

fn wide(size: Vec2, columns: usize) -> f32 {
    (size.x + GAP) * columns as f32 - GAP
}

/// How many tools go side by side: as few as show all of them in the height
/// of `room`, and no more than its width has space for.
fn columns(size: Vec2, room: Vec2) -> usize {
    let needs = |columns: usize| -> f32 {
        let group = |tools: &[Tool]| {
            let rows = tools.len().div_ceil(columns) as f32;
            TITLE + GAP + rows * (size.y + GAP)
        };
        GROUPS.iter().map(|(_, tools)| group(tools)).sum()
    };
    (2..=4)
        .rev()
        .filter(|c| *c == 2 || wide(size, *c) + SIDES + EDGE * 2.0 <= room.x)
        .reduce(|more, fewer| if needs(fewer) <= room.y { fewer } else { more })
        .unwrap_or(2)
}

/// Draws the shelf at the left of `view`, and says where it is.
pub fn show(ui: &egui::Ui, view: Rect, ed: &mut Editor, names: bool) -> Rect {
    let look = style::look(ui.ctx());
    let size = field(names);
    let at = view.left_top() + Vec2::new(EDGE, ABOVE);
    let high = height(view);
    let columns = columns(size, Vec2::new(view.width(), high));
    let width = wide(size, columns);
    let area = egui::Area::new(egui::Id::unique("shelf"))
        .fixed_pos(at)
        .constrain(false)
        .movable(false)
        .fade_in(false)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(look.title_bar.gamma_multiply(0.93))
                .stroke(Stroke::new(1.0, look.border))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(6, 4))
                .show(ui, |ui| {
                    ui.set_width(width);
                    ui.set_max_height(high);
                    // In a very low view it scrolls.
                    egui::ScrollArea::vertical()
                        .max_height(high)
                        .show(ui, |ui| groups(ui, ed, size, names, columns, &look));
                });
        });
    area.response.rect
}

fn groups(
    ui: &mut egui::Ui,
    ed: &mut Editor,
    size: Vec2,
    names: bool,
    columns: usize,
    look: &style::Look,
) {
    ui.spacing_mut().item_spacing = Vec2::splat(GAP);
    for (title, tools) in GROUPS {
        let (r, _) = ui.allocate_exact_size(Vec2::new(size.x, TITLE), Sense::hover());
        ui.painter().text(
            r.left_center() + Vec2::new(2.0, 0.0),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(11.0),
            look.muted,
        );
        for row in tools.chunks(columns) {
            ui.horizontal(|ui| {
                for t in row {
                    button(ui, ed, *t, size, names, look);
                }
            });
        }
    }
}

fn button(
    ui: &mut egui::Ui,
    ed: &mut Editor,
    tool: Tool,
    size: Vec2,
    names: bool,
    look: &style::Look,
) {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let on = ed.tool == tool;
    let label = tool.label();
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, label));
    if resp.clicked() {
        // A second click puts a tool away that makes pieces.
        if on && !tool.is_hand() {
            ed.put_down();
        } else if tool == Tool::Corners {
            ed.toggle_corners();
            if !on && ed.tool != tool {
                // Nothing with corners is selected yet: the next click does.
                ed.pick(tool);
            }
        } else {
            ed.pick(tool);
        }
    }
    let painter = ui.painter_at(r);
    if on {
        let edge = Stroke::new(1.5, look.select);
        let fill = look.select.gamma_multiply(0.28);
        painter.rect(r, 5.0, fill, edge, StrokeKind::Inside);
    } else if resp.hovered() {
        painter.rect_filled(r, 5.0, look.text.gamma_multiply(0.10));
    }
    let picture = Vec2::splat(29.0);
    let at = if names {
        egui::pos2(r.center().x, r.top() + 17.0)
    } else {
        r.center()
    };
    tool_icons::paint(&painter, Rect::from_center_size(at, picture), tool, look);
    if names {
        painter.text(
            egui::pos2(r.center().x, r.bottom() - 1.0),
            Align2::CENTER_BOTTOM,
            label,
            FontId::proportional(11.0),
            look.text,
        );
        if let Some(key) = tool.key() {
            let letter = painter.text(
                r.right_top() + Vec2::new(-4.0, 2.0),
                Align2::RIGHT_TOP,
                key.trim_start_matches("Shift+"),
                FontId::proportional(9.5),
                look.muted,
            );
            if key.starts_with("Shift+") {
                // The arrow on the Shift key, which the font does not have.
                let at = letter.left_center() + Vec2::new(-5.0, 0.0);
                let arrow = [
                    (0.0, -4.0),
                    (3.5, 0.0),
                    (1.5, 0.0),
                    (1.5, 3.5),
                    (-1.5, 3.5),
                    (-1.5, 0.0),
                    (-3.5, 0.0),
                ];
                let points = arrow.map(|(x, y)| at + Vec2::new(x, y)).to_vec();
                painter.add(egui::Shape::closed_line(
                    points,
                    Stroke::new(0.8, look.muted),
                ));
            }
        }
    }
    resp.on_hover_ui(|ui| {
        ui.set_max_width(260.0);
        ui.horizontal(|ui| {
            ui.strong(label);
            if let Some(key) = tool.key() {
                ui.label(RichText::new(key).color(look.muted));
            }
        });
        ui.label(tool.hint());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lower_view_gets_more_columns() {
        let size = field(true);
        let at = |width, height| columns(size, Vec2::new(width, height));
        assert_eq!(at(700.0, 800.0), 2);
        assert_eq!(at(700.0, 580.0), 3);
        assert_eq!(at(700.0, 420.0), 4);
        // And a narrow one does not: the shelf stays inside it.
        assert_eq!(at(230.0, 420.0), 3);
        assert_eq!(at(160.0, 420.0), 2);
        let narrow = Rect::from_min_size(Default::default(), Vec2::new(160.0, 420.0));
        assert!(covers(narrow, true) < 160.0);
    }

    #[test]
    fn every_tool_is_on_the_shelf_once() {
        let all: Vec<Tool> = tools().collect();
        for (i, tool) in all.iter().enumerate() {
            assert!(!all[..i].contains(tool), "{} is there twice", tool.label());
        }
        for marker in MarkerType::ALL {
            assert!(all.contains(&Tool::Marker(marker)), "{marker:?}");
        }
        assert_eq!(all.len(), 26);
    }
}

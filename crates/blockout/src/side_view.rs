//! The side view: all floors from the south, in a strip under the plan. It
//! shares the plan's place and zoom from west to east, so a room is under
//! itself. Clicking a floor goes to it.

use blockout_core::geom::SLAB;
use blockout_core::level::{Dir, MarkerType, Piece};
use dg_ui::egui_theme::mix;
use egui::{Color32, CursorIcon, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};

use crate::editor::Editor;
use crate::style;

/// How high the strip is, in points.
pub const HEIGHT: f32 = 130.0;
/// Room above the floors for the view's title.
const TITLE: f32 = 26.0;

pub fn show(ui: &egui::Ui, rect: Rect, ed: &mut Editor) {
    let look = style::look(ui.ctx());
    let resp = ui
        .interact(rect, egui::Id::unique("side_view"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, look.plan);

    let floors = ed.floors.list();
    let (low, high) = ed.built.bounds.map_or((0.0, 0.0), |b| (b.min.y, b.max.y));
    let low = low.min(floors[0].y - SLAB);
    let high = high.max(floors[floors.len() - 1].y + 3.0);
    let inner = Rect::from_min_max(
        rect.min + Vec2::new(0.0, TITLE),
        rect.max - Vec2::new(0.0, 4.0),
    );
    let k = inner.height() / (high - low);
    let to_y = |y: f32| inner.bottom() - (y - low) * k;
    let to_x = |x: f32| rect.center().x + (x - ed.plan.center.x) * ed.plan.scale;

    // The floors, as bands.
    let shown = ed.floor_shown();
    let under = |p: Pos2| ed.floors.at(low + (inner.bottom() - p.y) / k);
    let hovered = resp.hover_pos().map(under);
    for (i, f) in floors.iter().enumerate() {
        let top = floors.get(i + 1).map_or(inner.top(), |next| to_y(next.y));
        let band = Rect::from_x_y_ranges(rect.x_range(), top..=to_y(f.y));
        let tint = match (shown == Some(i), hovered == Some(i)) {
            (true, _) => 0.18,
            (false, true) => 0.08,
            _ => 0.0,
        };
        painter.rect_filled(band, 0.0, mix(look.plan, look.select, tint));
        painter.hline(rect.x_range(), to_y(f.y), Stroke::new(1.0, look.plan_major));
    }

    // Rooms, then what leads from floor to floor.
    let of_shown = |p: &Piece| shown.is_none_or(|f| ed.floors.of_piece(&ed.level, p) == f);
    for p in &ed.level.pieces {
        if let Piece::Room(r) = p {
            let b = Rect::from_x_y_ranges(
                to_x(r.x - r.w / 2.0)..=to_x(r.x + r.w / 2.0),
                to_y(r.y + r.h)..=to_y(r.y),
            );
            let line = if of_shown(p) {
                Stroke::new(2.0, look.text)
            } else {
                Stroke::new(1.0, look.muted)
            };
            painter.rect_stroke(b, 0.0, line, StrokeKind::Inside);
        }
    }
    for p in &ed.level.pieces {
        let (x, w, y, h, up) = match p {
            Piece::Stairs(s) => (s.x, s.w, s.y, s.h, s.up),
            Piece::Ramp(r) => (r.x, r.w, r.y, r.h, r.up),
            Piece::Lift(l) => {
                let from = Pos2::new(to_x(l.x), to_y(l.y + l.h));
                let to = Pos2::new(to_x(l.to_x), to_y(l.to_y + l.h));
                painter.line_segment([from, to], Stroke::new(2.0, look.select));
                continue;
            }
            Piece::Marker(m) if matches!(m.marker, MarkerType::Start | MarkerType::Goal) => {
                let [r, g, b] = m.marker.color().map(|v| (v * 255.0) as u8);
                let at = Pos2::new(to_x(m.x), to_y(m.y) - 5.0);
                painter.circle_filled(at, 4.0, Color32::from_rgb(r, g, b));
                continue;
            }
            _ => continue,
        };
        let (mut from, mut to) = (to_x(x - w / 2.0), to_x(x + w / 2.0));
        if up == Dir::West {
            std::mem::swap(&mut from, &mut to);
        }
        painter.line_segment(
            [Pos2::new(from, to_y(y)), Pos2::new(to, to_y(y + h))],
            Stroke::new(2.0, look.select),
        );
    }

    // Names at the right, where the title is not.
    for (i, f) in floors.iter().enumerate() {
        let top = floors.get(i + 1).map_or(inner.top(), |next| to_y(next.y));
        if to_y(f.y) - top < 11.0 {
            continue;
        }
        let color = if shown == Some(i) {
            look.text
        } else {
            look.muted
        };
        let galley =
            painter.layout_no_wrap(f.name.clone(), egui::FontId::proportional(11.0), color);
        let at = Pos2::new(rect.right() - 8.0, (top + to_y(f.y)) / 2.0)
            - Vec2::new(galley.size().x, galley.size().y / 2.0);
        painter.rect_filled(
            Rect::from_min_size(at, galley.size()).expand2(Vec2::new(3.0, 0.0)),
            2.0,
            look.label,
        );
        painter.galley(at, galley, color);
    }

    let clicked = resp.clicked().then(|| resp.interact_pointer_pos());
    let to = clicked.flatten().map(under);
    if to.is_some() {
        ed.show_floor(to);
    }
}

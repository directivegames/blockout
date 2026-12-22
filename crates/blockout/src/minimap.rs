//! The map in the corner while playing: the floor the player is on, from
//! above, north up, with the player in the middle.

use blockout_core::geom::{Part, Shape};
use blockout_core::level::{MarkerType, Role};
use egui::{Color32, FontId, Pos2, Rect, Stroke, StrokeKind, Vec2, vec2};
use glam::Vec3;

use crate::editor::Editor;
use crate::icons::{self, Icon};
use crate::play::Play;
use crate::style;

/// The map's width and height, in points.
const SIZE: f32 = 300.0;
/// How many metres it shows from side to side.
const SPAN: f32 = 50.0;

/// Where a point is on the map; one that is off the map is at its edge.
fn spot(map: Rect, player: Vec3, at: Vec3) -> (Pos2, bool) {
    let d = vec2(at.x - player.x, at.z - player.z) * (SIZE / SPAN);
    let inner = map.shrink(12.0);
    let p = map.center() + d;
    if inner.contains(p) {
        return (p, true);
    }
    // Toward it, as far as the edge.
    let half = inner.size() / 2.0;
    let k = (half.x / d.x.abs()).min(half.y / d.y.abs());
    (map.center() + d * k, false)
}

/// Draws the map in the top right corner of `area`.
pub fn show(ui: &egui::Ui, area: Rect, ed: &Editor, play: &Play) {
    let corner = area.right_top() + vec2(-12.0, 12.0);
    let map = Rect::from_min_size(corner - vec2(SIZE, 0.0), Vec2::splat(SIZE));
    let feet = play.sim.drawn().feet;
    let floor = ed.floors.at(feet.y);
    let painter = ui.painter_at(map);
    painter.rect_filled(map, 6.0, Color32::from_black_alpha(205));

    let scale = SIZE / SPAN;
    let to_map = |x: f32, z: f32| map.center() + vec2(x - feet.x, z - feet.z) * scale;
    let mut solids: Vec<_> = ed
        .built
        .solids
        .iter()
        // The player cannot see a blocker either.
        .filter(|s| s.role != Role::Blocker)
        .filter(|s| !ed.built.light.contains(&s.piece) || s.role == Role::Water)
        .filter(|s| ed.floors.of_solid(&ed.level, s) == Some(floor))
        .collect();
    solids.sort_by(|a, b| a.shape.bounds().max.y.total_cmp(&b.shape.bounds().max.y));
    for s in solids {
        let color = match s.part {
            Part::Floor | Part::Ceiling => Color32::from_gray(75),
            Part::Wall(_) => Color32::from_gray(205),
            _ => {
                let [r, g, b] = s.role.color().map(|v| (v * 215.0) as u8);
                Color32::from_rgb(r, g, b)
            }
        };
        match &s.shape {
            Shape::Box(b) | Shape::Wedge { b, .. } => {
                let r = Rect::from_min_max(to_map(b.min.x, b.min.z), to_map(b.max.x, b.max.z));
                painter.rect_filled(r, 0.0, color);
            }
            Shape::Cylinder { base, radius, .. } => {
                painter.circle_filled(to_map(base.x, base.z), radius * scale, color);
            }
            Shape::Hull(h) => {
                let points = h.outline.iter().map(|p| to_map(p.x, p.y)).collect();
                painter.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
            }
        }
    }

    for p in &ed.level.pieces {
        if ed.floors.of_piece(&ed.level, p) == floor
            && let Some(ride) = blockout_core::geom::ride(&ed.level, p)
        {
            let b = &ride.from;
            let r = Rect::from_min_max(to_map(b.min.x, b.min.z), to_map(b.max.x, b.max.z));
            painter.rect_filled(r, 1.0, style::rgb(ride.color));
        }
    }

    // The goals; an arrow beside one says it is on a floor above or below.
    let look = style::Look {
        dark: true,
        ..style::look(ui.ctx())
    };
    for (_, goal) in &play.goals {
        let (at, _) = spot(map, feet, *goal);
        let star = Rect::from_center_size(at, Vec2::splat(15.0));
        painter.circle_filled(at, 10.0, Color32::from_black_alpha(150));
        icons::paint(&painter, star, Icon::Marker(MarkerType::Goal), &look);
        let up = match ed.floors.at(goal.y).cmp(&floor) {
            std::cmp::Ordering::Equal => continue,
            std::cmp::Ordering::Greater => -1.0,
            std::cmp::Ordering::Less => 1.0,
        };
        // On the side that is toward the middle, where there is room.
        let side = if at.x > map.center().x { -15.0 } else { 15.0 };
        let c = at + vec2(side, 0.0);
        let arrow = [
            vec2(0.0, 5.0 * up),
            vec2(-5.0, -4.0 * up),
            vec2(5.0, -4.0 * up),
        ];
        painter.add(egui::Shape::convex_polygon(
            arrow.map(|d| c + d).to_vec(),
            style::marker_color(MarkerType::Goal, true),
            Stroke::new(1.0, Color32::BLACK),
        ));
    }

    // The player, pointing where they look.
    let ahead = vec2(play.yaw.sin(), -play.yaw.cos());
    let across = vec2(-ahead.y, ahead.x);
    let c = map.center();
    let arrow = |k: f32, color| {
        for side in [-1.0, 1.0] {
            painter.add(egui::Shape::convex_polygon(
                vec![
                    c + ahead * 9.0 * k,
                    c + (across * 6.0 * side - ahead * 7.0) * k,
                    c - ahead * 3.5 * k,
                ],
                color,
                Stroke::NONE,
            ));
        }
    };
    arrow(1.35, Color32::BLACK);
    arrow(1.0, Color32::from_rgb(90, 190, 255));

    let edge = Stroke::new(1.0, Color32::from_white_alpha(70));
    painter.rect_stroke(map, 6.0, edge, StrokeKind::Inside);
    painter.text(
        map.center_top() + vec2(0.0, 3.0),
        egui::Align2::CENTER_TOP,
        "N",
        FontId::proportional(11.0),
        Color32::from_white_alpha(190),
    );
    if ed.floors.list().len() > 1 {
        let name = painter.layout_no_wrap(
            ed.floors.list()[floor].name.clone(),
            FontId::proportional(12.0),
            Color32::WHITE,
        );
        let at = map.left_bottom() + vec2(8.0, -6.0 - name.size().y);
        let back = Rect::from_min_size(at, name.size()).expand2(vec2(4.0, 1.0));
        painter.rect_filled(back, 3.0, Color32::from_black_alpha(170));
        painter.galley(at, name, Color32::WHITE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_goal_off_the_map_is_at_its_edge_in_the_right_direction() {
        let map = Rect::from_min_size(Pos2::new(100.0, 50.0), Vec2::splat(SIZE));
        let at = |x: f32, z: f32| {
            spot(
                map,
                Vec3::new(5.0, 0.0, 5.0),
                Vec3::new(5.0 + x, 9.0, 5.0 + z),
            )
        };
        let c = map.center();
        assert_eq!(at(0.0, 0.0), (c, true));
        let (near, on) = at(3.0, -3.0);
        assert!(on && near.x > c.x && near.y < c.y, "north is up");
        let (far, on) = at(100.0, -50.0);
        assert!(!on && map.contains(far));
        let d = far - c;
        assert!((d.x / d.y + 2.0).abs() < 0.01, "{d:?}");
        assert!((far.x - (map.right() - 12.0)).abs() < 0.01);
    }
}

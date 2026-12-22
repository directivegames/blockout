//! Small pictures for the kinds of things in a level, drawn with lines so
//! they fit every theme and size.

use blockout_core::level::{Level, MarkerType, Piece, Role};
use egui::epaint::{Mesh, PathShape, PathStroke};
use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, Vec2, pos2};

use crate::style::{self, Look};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Icon {
    /// All floors of a level.
    Floors,
    Floor,
    Room,
    /// Filled with the colour of its role.
    Block(Role),
    Ramp,
    Stairs,
    Pillar,
    /// Filled with the colour of its role.
    Brush(Role),
    Curve,
    Lift,
    JumpPad,
    Teleporter,
    Door,
    Window,
    Hole,
    Marker(MarkerType),
    Lamp,
    Note,
}

impl Icon {
    pub fn of(level: &Level, piece: &Piece) -> Self {
        match piece {
            Piece::Room(_) => Icon::Room,
            Piece::Block(b) => Icon::Block(b.role),
            Piece::Ramp(_) => Icon::Ramp,
            Piece::Stairs(_) => Icon::Stairs,
            Piece::Pillar(_) => Icon::Pillar,
            Piece::Brush(b) => Icon::Brush(b.role),
            Piece::Curve(_) => Icon::Curve,
            Piece::Lift(_) => Icon::Lift,
            Piece::JumpPad(_) => Icon::JumpPad,
            Piece::Teleporter(_) => Icon::Teleporter,
            // As in the plan view: too high to step over is a window.
            Piece::Opening(o) if o.sill > level.player.step => Icon::Window,
            Piece::Opening(_) => Icon::Door,
            Piece::Cut(_) => Icon::Hole,
            Piece::Marker(m) => Icon::Marker(m.marker),
            Piece::Lamp(_) => Icon::Lamp,
            Piece::Note(_) => Icon::Note,
        }
    }
}

/// Draws `icon` in the square `r`.
pub fn paint(painter: &Painter, r: Rect, icon: Icon, look: &Look) {
    let at = |x: f32, y: f32| r.min + Vec2::new(x * r.width(), y * r.height());
    let points = |list: &[(f32, f32)]| -> Vec<Pos2> { list.iter().map(|p| at(p.0, p.1)).collect() };
    let width = (r.width() / 11.0).max(1.0);
    let ink = Stroke::new(width, look.text.gamma_multiply(0.8));
    let line = |list: &[(f32, f32)], stroke: Stroke| {
        painter.add(Shape::line(points(list), stroke));
    };
    // Outlined and filled; the corners must bulge outwards.
    let solid = |list: &[(f32, f32)], fill: Color32, stroke: Stroke| {
        painter.add(Shape::convex_polygon(points(list), fill, stroke));
    };
    let closed = |list: &[(f32, f32)], stroke: Stroke| {
        painter.add(Shape::closed_line(points(list), stroke));
    };
    let none = Color32::TRANSPARENT;

    match icon {
        Icon::Floors | Icon::Floor => {
            let top = [(0.0, 0.3), (0.5, 0.05), (1.0, 0.3), (0.5, 0.55)];
            if icon == Icon::Floors {
                solid(&top, none, ink);
                line(&[(0.0, 0.52), (0.5, 0.77), (1.0, 0.52)], ink);
                line(&[(0.0, 0.74), (0.5, 0.99), (1.0, 0.74)], ink);
            } else {
                let down = top.map(|(x, y)| (x, y + 0.2));
                solid(&down, look.select.gamma_multiply(0.35), ink);
            }
        }
        // Walls from above, with a way in.
        Icon::Room => line(
            &[
                (0.35, 0.93),
                (0.07, 0.93),
                (0.07, 0.07),
                (0.93, 0.07),
                (0.93, 0.93),
                (0.65, 0.93),
            ],
            ink,
        ),
        Icon::Block(role) => {
            let [cr, cg, cb] = role.color().map(|v| (v * 255.0) as u8);
            let hull = [
                (0.5, 0.02),
                (0.94, 0.26),
                (0.94, 0.74),
                (0.5, 0.98),
                (0.06, 0.74),
                (0.06, 0.26),
            ];
            solid(&hull, Color32::from_rgb(cr, cg, cb), ink);
            line(&[(0.06, 0.26), (0.5, 0.5), (0.94, 0.26)], ink);
            line(&[(0.5, 0.5), (0.5, 0.98)], ink);
        }
        Icon::Ramp => solid(&[(0.02, 0.88), (0.98, 0.14), (0.98, 0.88)], none, ink),
        Icon::Stairs => closed(
            &[
                (0.03, 0.95),
                (0.03, 0.68),
                (0.35, 0.68),
                (0.35, 0.38),
                (0.67, 0.38),
                (0.67, 0.08),
                (0.97, 0.08),
                (0.97, 0.95),
            ],
            ink,
        ),
        Icon::Pillar => {
            line(&[(0.15, 0.06), (0.85, 0.06)], ink);
            line(&[(0.15, 0.94), (0.85, 0.94)], ink);
            line(&[(0.32, 0.06), (0.32, 0.94)], ink);
            line(&[(0.68, 0.06), (0.68, 0.94)], ink);
        }
        Icon::Brush(role) => {
            let [cr, cg, cb] = role.color().map(|v| (v * 255.0) as u8);
            let hull = [(0.3, 0.05), (0.97, 0.3), (0.8, 0.95), (0.05, 0.7)];
            solid(&hull, Color32::from_rgb(cr, cg, cb), ink);
        }
        // An arch.
        Icon::Curve => {
            let arch: Vec<(f32, f32)> = (0..=10)
                .map(|i| {
                    let a = i as f32 / 10.0 * std::f32::consts::PI;
                    (0.5 - a.cos() * 0.43, 0.85 - a.sin() * 0.7)
                })
                .collect();
            line(&arch, Stroke::new(width * 1.8, ink.color));
        }
        // A platform with arrows up and down.
        Icon::Lift => {
            line(
                &[(0.05, 0.5), (0.95, 0.5)],
                Stroke::new(width * 1.8, ink.color),
            );
            line(&[(0.3, 0.25), (0.5, 0.05), (0.7, 0.25)], ink);
            line(&[(0.3, 0.75), (0.5, 0.95), (0.7, 0.75)], ink);
        }
        // Up from a plate.
        Icon::JumpPad => {
            line(
                &[(0.05, 0.93), (0.95, 0.93)],
                Stroke::new(width * 1.8, ink.color),
            );
            line(&[(0.5, 0.75), (0.5, 0.1)], ink);
            line(&[(0.22, 0.38), (0.5, 0.08), (0.78, 0.38)], ink);
        }
        // Two gates.
        Icon::Teleporter => {
            for x in [0.25, 0.75] {
                let ring: Vec<(f32, f32)> = (0..12)
                    .map(|i| {
                        let a = i as f32 / 12.0 * std::f32::consts::TAU;
                        (x + a.cos() * 0.2, 0.5 + a.sin() * 0.45)
                    })
                    .collect();
                closed(&ring, ink);
            }
        }
        Icon::Door => {
            closed(&[(0.2, 0.05), (0.8, 0.05), (0.8, 0.95), (0.2, 0.95)], ink);
            painter.circle_filled(at(0.62, 0.52), width, ink.color);
        }
        Icon::Window => {
            closed(
                &[(0.07, 0.15), (0.93, 0.15), (0.93, 0.85), (0.07, 0.85)],
                ink,
            );
            line(&[(0.5, 0.15), (0.5, 0.85)], ink);
            line(&[(0.07, 0.5), (0.93, 0.5)], ink);
        }
        Icon::Hole => {
            let square = [
                (0.08, 0.08),
                (0.92, 0.08),
                (0.92, 0.92),
                (0.08, 0.92),
                (0.08, 0.08),
            ];
            let dash = r.width() * 0.2;
            painter.extend(Shape::dashed_line(&points(&square), ink, dash, dash * 0.75));
        }
        // A bulb.
        Icon::Lamp => {
            painter.circle(
                at(0.5, 0.38),
                r.width() * 0.33,
                Color32::from_rgb(255, 205, 80),
                ink,
            );
            line(&[(0.36, 0.8), (0.64, 0.8)], ink);
            line(&[(0.42, 0.97), (0.58, 0.97)], ink);
        }
        Icon::Note => {
            closed(
                &[(0.12, 0.05), (0.88, 0.05), (0.88, 0.95), (0.12, 0.95)],
                ink,
            );
            for y in [0.3, 0.5, 0.7] {
                line(&[(0.3, y), (0.7, y)], ink);
            }
        }
        Icon::Marker(kind) => marker(painter, r, kind, look, width),
    }
}

fn marker(painter: &Painter, r: Rect, kind: MarkerType, look: &Look, width: f32) {
    let at = |x: f32, y: f32| pos2(r.left() + x * r.width(), r.top() + y * r.height());
    let color = style::marker_color(kind, look.dark);
    let ink = Stroke::new(width, color);
    let fill = |list: &[(f32, f32)]| {
        let points = list.iter().map(|p| at(p.0, p.1)).collect();
        painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
    };
    match kind {
        // "Play".
        MarkerType::Start => fill(&[(0.15, 0.05), (0.95, 0.5), (0.15, 0.95)]),
        // The same, hollow.
        MarkerType::Spawn => {
            let points = [(0.18, 0.1), (0.9, 0.5), (0.18, 0.9)].map(|p| at(p.0, p.1));
            painter.add(Shape::closed_line(points.to_vec(), ink));
        }
        MarkerType::Goal => star(painter, r, color),
        // A flag.
        MarkerType::Checkpoint => {
            painter.line_segment([at(0.2, 0.05), at(0.2, 0.98)], ink);
            fill(&[(0.2, 0.05), (0.95, 0.32), (0.2, 0.6)]);
        }
        // Cross hairs.
        MarkerType::Enemy => {
            painter.circle_stroke(r.center(), r.width() * 0.32, ink);
            for (from, to) in [
                ((0.5, 0.0), (0.5, 0.32)),
                ((0.5, 0.68), (0.5, 1.0)),
                ((0.0, 0.5), (0.32, 0.5)),
                ((0.68, 0.5), (1.0, 0.5)),
            ] {
                painter.line_segment([at(from.0, from.1), at(to.0, to.1)], ink);
            }
        }
        // A gem.
        MarkerType::Pickup => fill(&[(0.5, 0.02), (0.92, 0.5), (0.5, 0.98), (0.08, 0.5)]),
        MarkerType::Camera => {
            fill(&[(0.0, 0.22), (0.64, 0.22), (0.64, 0.78), (0.0, 0.78)]);
            fill(&[(0.7, 0.5), (1.0, 0.25), (1.0, 0.75)]);
        }
    }
}

fn star(painter: &Painter, r: Rect, color: Color32) {
    let center = r.center() + Vec2::new(0.0, r.height() * 0.04);
    let tips: Vec<Pos2> = (0..10)
        .map(|i| {
            let a = i as f32 * std::f32::consts::PI / 5.0;
            let radius = r.width() * if i % 2 == 0 { 0.53 } else { 0.23 };
            center + Vec2::new(a.sin(), -a.cos()) * radius
        })
        .collect();
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, color);
    for p in &tips {
        mesh.colored_vertex(*p, color);
    }
    for i in 0..10 {
        mesh.add_triangle(0, i + 1, (i + 1) % 10 + 1);
    }
    painter.add(Shape::mesh(mesh));
    // A thin line softens the edges.
    let edge = PathStroke::new(0.75, color);
    painter.add(PathShape::closed_line(tips, edge));
}

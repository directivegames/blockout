//! The pictures on the tool shelf. Each shows what the tool makes or does,
//! as a little scene seen from a corner. Orange is what the tool is about,
//! and arrows show what moves.

use blockout_core::level::MarkerType;
use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, Vec2};

use crate::editor::Tool;
use crate::icons::{self, Icon};
use crate::style::Look;

const ORANGE: Color32 = Color32::from_rgb(240, 146, 40);
const RED: Color32 = Color32::from_rgb(232, 66, 60);
const GREEN: Color32 = Color32::from_rgb(82, 172, 52);
const BLUE: Color32 = Color32::from_rgb(64, 134, 245);
const VIOLET: Color32 = Color32::from_rgb(168, 96, 224);
const YELLOW: Color32 = Color32::from_rgb(255, 204, 60);
/// The top, the left and the right side of a plain solid.
const STONE: [Color32; 3] = [
    Color32::from_rgb(214, 218, 226),
    Color32::from_rgb(164, 171, 184),
    Color32::from_rgb(122, 130, 146),
];

type P3 = (f32, f32, f32);
type P2 = (f32, f32);

struct Pen<'a> {
    painter: &'a Painter,
    r: Rect,
    ink: Stroke,
}

fn sides(c: Color32) -> [Color32; 3] {
    [
        c.lerp_to_gamma(Color32::WHITE, 0.25),
        c,
        c.lerp_to_gamma(Color32::BLACK, 0.28),
    ]
}

impl Pen<'_> {
    fn at(&self, (x, y): P2) -> Pos2 {
        self.r.min + Vec2::new(x * self.r.width(), y * self.r.height())
    }

    /// A place in the scene: x to the right and toward us, z to the left and
    /// toward us, y up, each from 0 to 1.
    fn see(&self, (x, y, z): P3) -> Pos2 {
        self.at((0.5 + (x - z) * 0.47, 0.5 + (x + z) * 0.24 - y * 0.5))
    }

    fn face(&self, points: &[P3], fill: Color32) {
        let points = points.iter().map(|p| self.see(*p)).collect();
        self.painter
            .add(Shape::convex_polygon(points, fill, self.ink));
    }

    /// A box from `a` to `b`: its top, left and right sides.
    fn solid(&self, a: P3, b: P3, [top, left, right]: [Color32; 3]) {
        let ((x0, y0, z0), (x1, y1, z1)) = (a, b);
        self.face(
            &[(x0, y0, z1), (x1, y0, z1), (x1, y1, z1), (x0, y1, z1)],
            left,
        );
        self.face(
            &[(x1, y0, z0), (x1, y0, z1), (x1, y1, z1), (x1, y1, z0)],
            right,
        );
        self.face(
            &[(x0, y1, z0), (x1, y1, z0), (x1, y1, z1), (x0, y1, z1)],
            top,
        );
    }

    fn line(&self, points: &[P2], stroke: Stroke) {
        let points = points.iter().map(|p| self.at(*p)).collect();
        self.painter.add(Shape::line(points, stroke));
    }

    fn flat(&self, points: &[P2], fill: Color32, stroke: Stroke) {
        let points = points.iter().map(|p| self.at(*p)).collect();
        self.painter
            .add(Shape::convex_polygon(points, fill, stroke));
    }

    fn dashed(&self, points: &[P2], stroke: Stroke) {
        let points: Vec<Pos2> = points.iter().map(|p| self.at(*p)).collect();
        self.painter
            .extend(Shape::dashed_line(&points, stroke, 3.0, 2.0));
    }

    /// A thick arrow with a dark edge, so it shows on anything.
    fn arrow(&self, from: P2, to: P2, color: Color32) {
        let (a, b) = (self.at(from), self.at(to));
        let way = (b - a).normalized();
        let head = self.r.width() * 0.25;
        let neck = b - way * head;
        let side = way.rot90() * head * 0.7;
        let dark = Color32::from_black_alpha(130);
        self.painter.line_segment([a, neck], Stroke::new(4.2, dark));
        self.painter.add(Shape::convex_polygon(
            vec![b, neck + side, neck - side],
            color,
            Stroke::new(1.4, dark),
        ));
        self.painter
            .line_segment([a, neck + way], Stroke::new(2.4, color));
    }

    /// A bent band between two lines with as many points.
    fn strip(&self, a: &[P2], b: &[P2], color: Color32) {
        let mut mesh = egui::epaint::Mesh::default();
        for (p, q) in a.iter().zip(b) {
            mesh.colored_vertex(self.at(*p), color);
            mesh.colored_vertex(self.at(*q), color);
        }
        for i in 0..a.len().saturating_sub(1) as u32 * 2 {
            mesh.add_triangle(i, i + 1, i + 2);
        }
        self.painter.add(Shape::mesh(mesh));
    }

    /// Points on an ellipse, from angle `a` to `b` (0 is right, going down).
    fn oval(&self, (x, y): P2, (w, h): P2, a: f32, b: f32) -> Vec<P2> {
        (0..=20)
            .map(|i| {
                let t = a + (b - a) * i as f32 / 20.0;
                (x + t.cos() * w, y + t.sin() * h)
            })
            .collect()
    }

    /// Somebody standing with the feet at `x`, `y`.
    fn person(&self, (x, y): P2, tall: f32, color: Color32) {
        let head = tall * 0.17;
        let body = [
            (x - tall * 0.2, y - tall * 0.62),
            (x + tall * 0.2, y - tall * 0.62),
            (x + tall * 0.13, y),
            (x - tall * 0.13, y),
        ];
        self.flat(&body, color, self.ink);
        let r = head * self.r.width();
        self.painter
            .circle(self.at((x, y - tall + head)), r, color, self.ink);
    }
}

pub fn paint(painter: &Painter, r: Rect, tool: Tool, look: &Look) {
    let ink = Stroke::new(
        1.0,
        look.text.gamma_multiply(if look.dark { 0.55 } else { 0.8 }),
    );
    let pen = Pen { painter, r, ink };
    let bold = Stroke::new(2.0, look.text);
    let full = std::f32::consts::TAU;
    // The ground that a thing stands on.
    let ground = |pen: &Pen| {
        let tile = look.text.gamma_multiply(0.13);
        pen.face(
            &[
                (0.0, 0.0, 0.0),
                (1.0, 0.0, 0.0),
                (1.0, 0.0, 1.0),
                (0.0, 0.0, 1.0),
            ],
            tile,
        );
    };
    match tool {
        // The mouse pointer over a box drawn around things.
        Tool::Select => {
            let frame = [
                (0.06, 0.1),
                (0.94, 0.1),
                (0.94, 0.9),
                (0.06, 0.9),
                (0.06, 0.1),
            ];
            pen.dashed(&frame, Stroke::new(1.4, ORANGE));
            let edge = Stroke::new(1.0, look.title_bar);
            pen.flat(
                &[(0.52, 0.52), (0.64, 0.46), (0.76, 0.76), (0.64, 0.81)],
                look.text,
                edge,
            );
            pen.flat(&[(0.32, 0.2), (0.76, 0.55), (0.32, 0.72)], look.text, edge);
        }
        // Arrows along the three axes, in their colours.
        Tool::Move => {
            pen.arrow((0.5, 0.58), (0.5, 0.0), GREEN);
            pen.arrow((0.5, 0.58), (1.0, 0.86), RED);
            pen.arrow((0.5, 0.58), (0.0, 0.86), BLUE);
            painter.circle(pen.at((0.5, 0.58)), 2.6, Color32::WHITE, ink);
        }
        // A block, and the way round it.
        Tool::Rotate => {
            let part = |a: P3, b: P3| pen.solid(a, b, STONE);
            part((0.25, 0.25, 0.25), (0.75, 0.75, 0.75));
            for (a, b) in [(0.35, 2.6), (3.5, 5.75)] {
                let arc = pen.oval((0.5, 0.52), (0.47, 0.42), a, b);
                pen.line(&arc[..18], Stroke::new(4.2, Color32::from_black_alpha(130)));
                pen.line(&arc[..18], Stroke::new(2.4, GREEN));
                pen.arrow(arc[16], arc[20], GREEN);
            }
        }
        // A small block that becomes a large one.
        Tool::Scale => {
            let line = Stroke::new(1.3, look.text.gamma_multiply(0.8));
            let p = |p: P3| {
                let at = pen.see(p) - r.min;
                (at.x / r.width(), at.y / r.height())
            };
            let around = [
                p((0.0, 1.0, 0.0)),
                p((1.0, 1.0, 0.0)),
                p((1.0, 0.0, 0.0)),
                p((1.0, 0.0, 1.0)),
                p((0.0, 0.0, 1.0)),
                p((0.0, 1.0, 1.0)),
                p((0.0, 1.0, 0.0)),
            ];
            pen.dashed(&around, line);
            pen.solid((0.0, 0.0, 0.45), (0.55, 0.55, 1.0), sides(ORANGE));
            pen.arrow((0.5, 0.5), (0.93, 0.1), look.text);
        }
        // A block with a corner pulled out.
        Tool::Corners => {
            let [top, left, right] = sides(ORANGE);
            let (a, b, c) = ((0.1, 0.44), (0.4, 0.29), (0.8, 0.2));
            let (d, e, f, g) = ((0.44, 0.56), (0.1, 0.8), (0.44, 0.95), (0.76, 0.76));
            pen.dashed(
                &[b, (0.76, 0.42), d],
                Stroke::new(1.3, look.text.gamma_multiply(0.8)),
            );
            pen.flat(&[a, d, f, e], left, ink);
            pen.flat(&[d, c, g, f], right, ink);
            pen.flat(&[a, b, c, d], top, ink);
            for p in [a, b, d, e, f, g] {
                let dot = Rect::from_center_size(pen.at(p), Vec2::splat(4.0));
                let edge = Stroke::new(1.0, BLUE);
                painter.rect(dot, 0.5, Color32::WHITE, edge, egui::StrokeKind::Middle);
            }
            let dot = Rect::from_center_size(pen.at(c), Vec2::splat(6.5));
            let edge = Stroke::new(1.0, ink.color);
            let yellow = Color32::from_rgb(255, 208, 40);
            painter.rect(dot, 0.5, yellow, edge, egui::StrokeKind::Middle);
        }
        // Four walls and a floor, open at the top.
        Tool::Room => {
            let floor = [
                (0.0, 0.0, 0.0),
                (1.0, 0.0, 0.0),
                (1.0, 0.0, 1.0),
                (0.0, 0.0, 1.0),
            ];
            pen.face(&floor, sides(ORANGE)[0]);
            let h = 0.75;
            pen.face(
                &[
                    (0.0, 0.0, 0.0),
                    (1.0, 0.0, 0.0),
                    (1.0, h, 0.0),
                    (0.0, h, 0.0),
                ],
                STONE[1],
            );
            pen.face(
                &[
                    (0.0, 0.0, 0.0),
                    (0.0, 0.0, 1.0),
                    (0.0, h, 1.0),
                    (0.0, h, 0.0),
                ],
                STONE[0],
            );
            // The near walls are cut low, to see in.
            pen.face(
                &[
                    (0.0, 0.0, 1.0),
                    (1.0, 0.0, 1.0),
                    (1.0, 0.18, 1.0),
                    (0.0, 0.18, 1.0),
                ],
                STONE[1],
            );
            pen.face(
                &[
                    (1.0, 0.0, 0.0),
                    (1.0, 0.0, 1.0),
                    (1.0, 0.18, 1.0),
                    (1.0, 0.18, 0.0),
                ],
                STONE[2],
            );
        }
        // A wall with a way through it.
        Tool::Opening => {
            pen.solid((0.0, 0.0, 0.42), (1.0, 1.0, 0.62), STONE);
            let door = [
                (0.3, 0.0, 0.62),
                (0.7, 0.0, 0.62),
                (0.7, 0.7, 0.62),
                (0.3, 0.7, 0.62),
            ];
            pen.face(&door, Color32::from_rgb(44, 48, 58));
            let open = [
                (0.3, 0.0, 0.62),
                (0.3, 0.0, 1.0),
                (0.3, 0.7, 1.0),
                (0.3, 0.7, 0.62),
            ];
            pen.face(&open, ORANGE);
        }
        Tool::Block => pen.solid((0.05, 0.0, 0.05), (0.95, 0.85, 0.95), sides(ORANGE)),
        Tool::Ramp => {
            ground(&pen);
            let [top, left, right] = sides(ORANGE);
            pen.face(
                &[(0.15, 0.0, 0.0), (0.85, 0.0, 0.0), (0.85, 0.85, 0.0)],
                right,
            );
            pen.face(
                &[
                    (0.15, 0.0, 1.0),
                    (0.15, 0.85, 0.0),
                    (0.85, 0.85, 0.0),
                    (0.85, 0.0, 1.0),
                ],
                top,
            );
            pen.face(
                &[(0.85, 0.0, 1.0), (0.85, 0.0, 0.0), (0.85, 0.85, 0.0)],
                left,
            );
        }
        Tool::Stairs => {
            // From the back: the nearer steps cover the lower part.
            for i in 0..4 {
                let n = i as f32;
                let high = 0.9 - n * 0.225;
                pen.solid(
                    (0.12, 0.0, n * 0.25),
                    (0.88, high, (n + 1.0) * 0.25),
                    sides(ORANGE),
                );
            }
        }
        Tool::Pillar => {
            let foot = pen.oval((0.5, 0.88), (0.4, 0.11), 0.0, full);
            pen.flat(&foot[..20], STONE[1], ink);
            let shaft = [(0.27, 0.12), (0.73, 0.12), (0.73, 0.86), (0.27, 0.86)];
            pen.flat(&shaft, ORANGE, ink);
            let shade = [(0.56, 0.12), (0.73, 0.12), (0.73, 0.86), (0.56, 0.86)];
            pen.flat(&shade, sides(ORANGE)[2], Stroke::NONE);
            let top = pen.oval((0.5, 0.12), (0.4, 0.1), 0.0, full);
            pen.flat(&top[..20], STONE[0], ink);
        }
        // A floor with a piece out of it.
        Tool::Cut => {
            pen.solid((0.0, 0.1, 0.0), (1.0, 0.35, 1.0), STONE);
            let hole = [
                (0.25, 0.35, 0.25),
                (0.75, 0.35, 0.25),
                (0.75, 0.35, 0.75),
                (0.25, 0.35, 0.75),
            ];
            pen.face(&hole, Color32::from_rgb(30, 33, 42));
            pen.arrow((0.5, 0.0), (0.5, 0.48), ORANGE);
        }
        // An uneven solid with corners to drag.
        Tool::Brush => {
            let [top, left, right] = sides(ORANGE);
            let (a, b, c) = ((0.06, 0.38), (0.42, 0.1), (0.94, 0.26));
            let (d, e, f) = ((0.56, 0.48), (0.14, 0.78), (0.6, 0.95));
            let g = (0.88, 0.66);
            pen.flat(&[a, d, f, e], left, ink);
            pen.flat(&[d, c, g, f], right, ink);
            pen.flat(&[a, b, c, d], top, ink);
            for p in [a, b, c, d, e, f, g] {
                let dot = Rect::from_center_size(pen.at(p), Vec2::splat(4.4));
                painter.rect(
                    dot,
                    0.5,
                    Color32::WHITE,
                    Stroke::new(1.0, BLUE),
                    egui::StrokeKind::Middle,
                );
            }
        }
        Tool::Curve => {
            let pi = std::f32::consts::PI;
            let outer = pen.oval((0.42, 0.62), (0.4, 0.5), pi, full);
            let inner = pen.oval((0.42, 0.62), (0.22, 0.31), pi, full);
            let back = |p: P2| (p.0 + 0.17, p.1 - 0.08);
            let [top, left, _] = sides(ORANGE);
            pen.strip(
                &inner,
                &inner.iter().map(|p| back(*p)).collect::<Vec<_>>(),
                sides(ORANGE)[2],
            );
            pen.strip(
                &outer,
                &outer.iter().map(|p| back(*p)).collect::<Vec<_>>(),
                top,
            );
            pen.strip(&outer, &inner, left);
            let legs = |x0: f32, x1: f32| {
                pen.flat(
                    &[(x0, 0.62), (x1, 0.62), (x1, 0.94), (x0, 0.94)],
                    left,
                    Stroke::NONE,
                );
            };
            pen.flat(
                &[(0.82, 0.62), (0.99, 0.54), (0.99, 0.86), (0.82, 0.94)],
                sides(ORANGE)[2],
                ink,
            );
            pen.flat(
                &[(0.2, 0.62), (0.37, 0.54), (0.37, 0.86), (0.2, 0.94)],
                sides(ORANGE)[2],
                ink,
            );
            legs(0.02, 0.2);
            legs(0.64, 0.82);
            pen.line(&outer, ink);
            pen.line(&inner, ink);
            pen.line(&[(0.02, 0.62), (0.02, 0.94), (0.2, 0.94), (0.2, 0.62)], ink);
            pen.line(
                &[(0.64, 0.62), (0.64, 0.94), (0.82, 0.94), (0.82, 0.62)],
                ink,
            );
        }
        Tool::Lamp => {
            for i in 0..8 {
                let a = i as f32 / 8.0 * full + full / 16.0;
                let ray = |k: f32| (0.5 + a.cos() * k, 0.42 + a.sin() * k);
                pen.line(&[ray(0.36), ray(0.48)], Stroke::new(1.8, ORANGE));
            }
            painter.circle(pen.at((0.5, 0.42)), r.width() * 0.26, YELLOW, ink);
            pen.flat(
                &[(0.38, 0.68), (0.62, 0.68), (0.59, 0.92), (0.41, 0.92)],
                STONE[2],
                ink,
            );
        }
        // Somebody on a platform that goes up and down.
        Tool::Lift => {
            pen.dashed(&[(0.08, 0.2), (0.62, 0.2)], Stroke::new(1.4, look.text));
            pen.flat(
                &[(0.02, 0.74), (0.66, 0.74), (0.66, 0.9), (0.02, 0.9)],
                ORANGE,
                ink,
            );
            pen.person((0.34, 0.74), 0.46, STONE[0]);
            pen.arrow((0.84, 0.5), (0.84, 0.04), GREEN);
            pen.arrow((0.84, 0.5), (0.84, 0.96), GREEN);
        }
        // The way of a throw.
        Tool::JumpPad => {
            pen.flat(
                &[(0.0, 0.8), (0.42, 0.8), (0.42, 0.94), (0.0, 0.94)],
                ORANGE,
                ink,
            );
            let way = pen.oval(
                (0.55, 0.78),
                (0.35, 0.66),
                std::f32::consts::PI,
                full - 0.25,
            );
            pen.dashed(&way[..18], bold);
            pen.arrow(way[16], way[20], GREEN);
            pen.person((0.5, 0.4), 0.34, STONE[0]);
        }
        // In at one gate, out at the other.
        Tool::Teleporter => {
            for x in [0.2, 0.8] {
                let gate = pen.oval((x, 0.5), (0.17, 0.46), 0.0, full);
                pen.flat(
                    &gate[..20],
                    VIOLET.gamma_multiply(0.45),
                    Stroke::new(2.0, VIOLET),
                );
            }
            pen.arrow((0.16, 0.5), (0.84, 0.5), look.text);
        }
        Tool::Marker(kind) => marker(&pen, kind, look),
        Tool::Note => {
            let paper = [(0.1, 0.08), (0.9, 0.08), (0.9, 0.68), (0.1, 0.68)];
            pen.flat(&[(0.26, 0.66), (0.52, 0.66), (0.26, 0.96)], YELLOW, ink);
            pen.flat(&paper, YELLOW, ink);
            let line = Stroke::new(1.6, Color32::from_rgb(96, 70, 10));
            for (y, to) in [(0.25, 0.76), (0.39, 0.76), (0.53, 0.56)] {
                pen.line(&[(0.24, y), (to, y)], line);
            }
        }
    }
}

/// Markers have the colours they have in the views.
fn marker(pen: &Pen, kind: MarkerType, look: &Look) {
    let color = crate::style::rgb(kind.color());
    let bold = Stroke::new(2.0, look.text);
    let pole = |x: f32| pen.line(&[(x, 0.04), (x, 0.97)], bold);
    match kind {
        // Somebody about to go.
        MarkerType::Start => {
            pen.person((0.3, 0.95), 0.86, color);
            pen.flat(&[(0.6, 0.3), (0.98, 0.52), (0.6, 0.74)], color, pen.ink);
        }
        // Somebody more.
        MarkerType::Spawn => {
            pen.person((0.34, 0.95), 0.86, color);
            for line in [[(0.8, 0.14), (0.8, 0.5)], [(0.62, 0.32), (0.98, 0.32)]] {
                pen.line(&line, Stroke::new(2.6, look.text));
            }
        }
        // The flag at the end of a race.
        MarkerType::Goal => {
            pole(0.12);
            let (w, h) = (0.2, 0.15);
            for i in 0..12 {
                let (x, y) = (0.14 + (i % 4) as f32 * w, 0.06 + (i / 4) as f32 * h);
                let dark = (i % 4 + i / 4) % 2 == 0;
                let fill = if dark { Color32::from_gray(28) } else { color };
                pen.flat(
                    &[(x, y), (x + w, y), (x + w, y + h), (x, y + h)],
                    fill,
                    Stroke::NONE,
                );
            }
            pen.line(
                &[(0.14, 0.06), (0.94, 0.06), (0.94, 0.51), (0.14, 0.51)],
                pen.ink,
            );
        }
        MarkerType::Checkpoint => {
            pole(0.18);
            pen.flat(&[(0.2, 0.06), (0.94, 0.32), (0.2, 0.58)], color, pen.ink);
        }
        // Somebody in the cross hairs.
        MarkerType::Enemy => {
            pen.person((0.5, 0.84), 0.62, color);
            let ring = Stroke::new(1.8, look.text);
            pen.painter
                .circle_stroke(pen.r.center(), pen.r.width() * 0.42, ring);
            for (a, b) in [
                ((0.5, 0.0), (0.5, 0.16)),
                ((0.5, 0.84), (0.5, 1.0)),
                ((0.0, 0.5), (0.16, 0.5)),
                ((0.84, 0.5), (1.0, 0.5)),
            ] {
                pen.line(&[a, b], ring);
            }
        }
        // A cut gem.
        MarkerType::Pickup => {
            let [light, plain, dark] = sides(color);
            pen.flat(&[(0.05, 0.36), (0.35, 0.36), (0.5, 0.95)], plain, pen.ink);
            pen.flat(&[(0.35, 0.36), (0.65, 0.36), (0.5, 0.95)], light, pen.ink);
            pen.flat(&[(0.65, 0.36), (0.95, 0.36), (0.5, 0.95)], dark, pen.ink);
            pen.flat(
                &[(0.05, 0.36), (0.25, 0.1), (0.75, 0.1), (0.95, 0.36)],
                light,
                pen.ink,
            );
        }
        MarkerType::Camera => {
            let r = pen.r.shrink(pen.r.width() * 0.04);
            icons::paint(pen.painter, r, Icon::Marker(kind), look);
            pen.painter.circle(
                pen.at((0.33, 0.5)),
                4.0,
                BLUE,
                Stroke::new(1.5, look.title_bar),
            );
        }
    }
}

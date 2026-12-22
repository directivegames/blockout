//! The plan view: the level from above, north up, drawn with egui. Pieces
//! are picked, moved and resized here, and new ones drawn out with the
//! tools.

use blockout_core::check::{Severity, strips};
use blockout_core::command::Command;
use blockout_core::geom::{Shape, piece_bounds, ride};
use blockout_core::level::{
    Block, Brush, Curve, Cut, Dir, JumpPad, Lamp, Lift, Marker, MarkerType, Note, Opening, Piece,
    Pillar, Ramp, Role, Room, Stairs, Teleporter, snap,
};
use blockout_core::plan::shown_parts;
use egui::{Color32, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use glam::{Vec2 as V2, Vec3};

use crate::editor::{Editor, Tool};
use crate::gizmo::{self, Grab, Lens};
use crate::style::{self, Look};

/// A drag in the plan view.
#[derive(Debug, Clone)]
pub enum PlanDrag {
    Pan,
    Zoom,
    /// Moving, turning or scaling the selection.
    Grab(Grab),
    /// A box around pieces, from here.
    Box(Pos2),
    Resize {
        name: String,
        grip: Grip,
    },
    Create {
        tool: Tool,
        start: V2,
    },
}

/// What a handle of the selected piece moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Grip {
    /// The edges of its footprint: which edges (-1 west/north edge, 1
    /// east/south edge, 0 neither) on x and z.
    Side(i8, i8),
    /// A corner of a brush, by its place in the list, with those right above
    /// and below it.
    Corner(usize),
    /// Where a jump pad, a teleporter or a lift takes the player.
    To,
}

/// With more pieces than this, only rooms and markers get their names.
const MOST_NAMED: usize = 300;

struct View {
    rect: Rect,
    center: V2,
    scale: f32,
}

impl View {
    fn to_screen(&self, x: f32, z: f32) -> Pos2 {
        let p = (V2::new(x, z) - self.center) * self.scale;
        self.rect.center() + Vec2::new(p.x, p.y)
    }

    fn to_world(&self, p: Pos2) -> V2 {
        let d = p - self.rect.center();
        self.center + V2::new(d.x, d.y) / self.scale
    }

    fn rect_world(&self, x0: f32, z0: f32, x1: f32, z1: f32) -> Rect {
        Rect::from_two_pos(self.to_screen(x0, z0), self.to_screen(x1, z1))
    }
}

fn color(c: [f32; 3], k: f32) -> Color32 {
    Color32::from_rgb(
        (c[0] * k * 255.0).clamp(0.0, 255.0) as u8,
        (c[1] * k * 255.0).clamp(0.0, 255.0) as u8,
        (c[2] * k * 255.0).clamp(0.0, 255.0) as u8,
    )
}

/// Fits the level in the view.
/// The left `covered` points of `rect` stay free: the tools float there.
pub fn frame(ed: &mut Editor, rect: Rect, covered: f32) {
    if let Some(b) = ed.focus_box().or(ed.built.bounds) {
        let size = V2::new(b.size().x, b.size().z).max(V2::splat(4.0));
        ed.plan.center = V2::new(b.center().x, b.center().z);
        ed.plan.scale = ((rect.width() - covered - 60.0) / size.x)
            .min((rect.height() - 60.0) / size.y)
            .clamp(2.0, 200.0);
        ed.plan.center.x -= covered / 2.0 / ed.plan.scale;
    }
}

/// What the picture in [`Layer`] depends on.
#[derive(Clone, PartialEq)]
struct Drawn {
    version: u64,
    scale: f32,
    pixels_per_point: f32,
    floor: Option<usize>,
    cut: Option<f32>,
    /// The floor below, the reach, and the blockers.
    shows: [bool; 3],
    selection: Vec<String>,
    muted: Color32,
}

/// The solids, the floor below and the reach, as drawn last. A large level
/// has too many to draw them anew for every frame.
pub struct Layer {
    of: Drawn,
    mesh: std::sync::Arc<egui::Mesh>,
    /// Where the middle of the world is on screen.
    middle: Pos2,
    /// The part of the screen it was drawn for: more than shows, so there
    /// is some room to pan.
    area: Rect,
}

#[cfg(test)]
impl Layer {
    pub fn mesh(&self) -> std::sync::Arc<egui::Mesh> {
        self.mesh.clone()
    }
}

/// Draws the solids, the floor below and the reach.
fn base(painter: &egui::Painter, ed: &mut Editor, v: &View, look: &style::Look, fresh: f32) {
    let pixels_per_point = painter.pixels_per_point();
    let of = Drawn {
        version: ed.scene_version,
        scale: v.scale,
        pixels_per_point,
        floor: ed.floor_shown(),
        cut: ed.cut,
        shows: [ed.show_below, ed.show_reach, ed.hide_blockers],
        selection: ed.selection.clone(),
        muted: look.muted,
    };
    let middle = v.to_screen(0.0, 0.0);
    if let Some(layer) = &mut ed.plan_layer
        && layer.of == of
    {
        // Moved by whole pixels, so that thin lines stay sharp.
        let by = ((middle - layer.middle) * pixels_per_point).round() / pixels_per_point;
        if layer.area.translate(by).contains_rect(v.rect) {
            if by != Vec2::ZERO {
                std::sync::Arc::make_mut(&mut layer.mesh).translate(by);
                layer.middle += by;
                layer.area = layer.area.translate(by);
            }
            painter.add(egui::Shape::Mesh(layer.mesh.clone()));
            return;
        }
    }
    let area = v.rect.expand2(v.rect.size() / 2.0);
    let options = painter.ctx().tessellation_options(|o| *o);
    let mut tessellator =
        egui::epaint::Tessellator::new(pixels_per_point, options, [1, 1], Vec::new());
    tessellator.set_clip_rect(area);
    let mut mesh = egui::Mesh::default();
    // Solids beside each other need no soft edges, which would show as seams.
    let mut hard = egui::epaint::Tessellator::new(
        pixels_per_point,
        egui::epaint::TessellationOptions {
            feathering: false,
            ..options
        },
        [1, 1],
        Vec::new(),
    );
    hard.set_clip_rect(area);
    for shape in base_shapes(ed, v, look, fresh, area) {
        match shape {
            egui::Shape::Path(_) => hard.tessellate_shape(shape, &mut mesh),
            _ => tessellator.tessellate_shape(shape, &mut mesh),
        }
    }
    let mesh = std::sync::Arc::new(mesh);
    painter.add(egui::Shape::Mesh(mesh.clone()));
    ed.plan_layer = Some(Layer {
        of,
        mesh,
        middle,
        area,
    });
}

fn base_shapes(
    ed: &Editor,
    v: &View,
    look: &style::Look,
    fresh: f32,
    area: Rect,
) -> Vec<egui::Shape> {
    let mut out: Vec<egui::Shape> = Vec::new();
    let shown = ed.floor_shown();

    // Shapes, lower first.
    let mut solids: Vec<_> = ed
        .built
        .solids
        .iter()
        .filter(|s| ed.cut.is_none_or(|c| s.shape.bounds().min.y < c))
        .filter(|s| {
            let name = ed.level.pieces.get(s.piece).map(|p| p.name());
            let beam = ed.built.light.contains(&s.piece) && s.role != Role::Water;
            (ed.shows(s.role) && !beam) || name.is_some_and(|n| ed.selection.iter().any(|x| x == n))
        })
        .filter(|s| shown.is_none_or(|f| ed.floors.of_solid(&ed.level, s) == Some(f)))
        .collect();
    solids.sort_by(|a, b| a.shape.bounds().max.y.total_cmp(&b.shape.bounds().max.y));
    let (lo, hi) = solids.iter().fold((f32::MAX, f32::MIN), |(lo, hi), s| {
        let y = s.shape.bounds().max.y;
        (lo.min(y), hi.max(y))
    });
    for s in &solids {
        let b = s.shape.bounds();
        if !v
            .rect_world(b.min.x, b.min.z, b.max.x, b.max.z)
            .intersects(area)
        {
            continue;
        }
        let t = if hi > lo {
            (b.max.y - lo) / (hi - lo)
        } else {
            1.0
        };
        let base = s.role.color();
        let mut fill = color(base, 0.72 + 0.28 * t);
        if s.role == Role::Blocker {
            fill = fill.gamma_multiply(0.4);
        }
        let line = Stroke::new(1.0, color(base, 0.45));
        match &s.shape {
            Shape::Box(b) | Shape::Wedge { b, .. } => {
                let r = v.rect_world(b.min.x, b.min.z, b.max.x, b.max.z);
                out.push(
                    egui::epaint::RectShape::new(r, 0.0, fill, line, StrokeKind::Inside).into(),
                );
                if let Shape::Wedge { up, .. } = &s.shape {
                    chevron(&mut out, r, *up, color(base, 0.4));
                }
            }
            Shape::Cylinder {
                base: c, radius, ..
            } => {
                let p = v.to_screen(c.x, c.z);
                out.push(
                    egui::epaint::CircleShape {
                        center: p,
                        radius: radius * v.scale,
                        fill,
                        stroke: line,
                    }
                    .into(),
                );
            }
            Shape::Hull(h) => {
                let pts = h.outline.iter().map(|p| v.to_screen(p.x, p.y)).collect();
                out.push(egui::Shape::convex_polygon(pts, fill, Stroke::NONE));
                // Upright edges are points from above, and the top and the
                // bottom of a wall are one line.
                let mut lines: Vec<[[i32; 2]; 2]> = Vec::with_capacity(h.edges.len());
                for [a, b] in &h.edges {
                    let at = |p: &Vec3| [p.x, p.z].map(|v| (v * 1000.0).round() as i32);
                    let (a, b) = (at(a), at(b));
                    let one = [a.min(b), a.max(b)];
                    if a != b && !lines.contains(&one) {
                        lines.push(one);
                    }
                }
                for one in lines {
                    let ends = one.map(|[x, z]| v.to_screen(x as f32 / 1000.0, z as f32 / 1000.0));
                    out.push(egui::Shape::line_segment(ends, line));
                }
            }
        }
    }

    // The floor below, in outline.
    if ed.show_below
        && let Some(below) = shown.and_then(|f| f.checked_sub(1))
    {
        for p in &ed.level.pieces {
            if ed.floors.of_piece(&ed.level, p) == below
                && matches!(
                    p,
                    Piece::Room(_) | Piece::Block(_) | Piece::Pillar(_) | Piece::Brush(_)
                )
                && let Some(b) = piece_bounds(&ed.level, p)
            {
                let r = v.rect_world(b.min.x, b.min.z, b.max.x, b.max.z);
                if r.intersects(area) {
                    out.extend(dashes(r, Stroke::new(1.0, look.muted)));
                }
            }
        }
    }

    // Reach: unreachable places in red (reachable ones are the norm).
    if ed.show_reach {
        let size = ed.report.cell;
        let half = size / 2.0;
        let red = Color32::from_rgba_unmultiplied(230, 40, 40, 90).gamma_multiply(fresh);
        let cells = ed.report.cells.iter().filter(|(p, ok)| {
            !*ok && !ed.cut.is_some_and(|c| p[1] >= c)
                && shown.is_none_or(|f| ed.floors.at(p[1]) == f)
        });
        // From above, height makes no difference.
        let flat = cells.map(|(p, ok)| ([p[0], 0.0, p[2]], *ok));
        for s in strips(flat, size) {
            let (z, x0, x1) = (s.from[2], s.from[0] - half, s.to[0] + half);
            let r = v.rect_world(x0, z - half, x1, z + half);
            if r.intersects(area) {
                out.push(egui::Shape::rect_filled(r, 0.0, red));
            }
        }
    }
    out
}

/// Draws the view. `trails` also shows where the player went.
pub fn show(ui: &mut egui::Ui, rect: Rect, ed: &mut Editor, trails: bool) {
    let id = egui::Id::unique("plan_view");
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    ed.plan_rect = Some(rect);
    let v = View {
        rect,
        center: ed.plan.center,
        scale: ed.plan.scale,
    };
    let look = style::look(ui.ctx());
    painter.rect_filled(rect, 0.0, look.plan);
    grid(&painter, &v, &look);

    // What the checks found fades once the level has changed.
    let fresh = if ed.checks_old { 0.35 } else { 1.0 };
    base(&painter, ed, &v, &look, fresh);

    let shown = ed.floor_shown();
    let on_floor = |p: &Piece| ed.on_floor(p);
    let height_shown = |y: f32| shown.is_none_or(|f| ed.floors.at(y) == f);
    // A line between floors shows on both.
    let line_shown = |a: [f32; 3], b: [f32; 3]| height_shown(a[1]) || height_shown(b[1]);

    // Jump pads, teleporters and lifts, and where they go.
    for p in ed.level.pieces.iter().filter(|p| on_floor(p)) {
        let Some(ride) = ride(&ed.level, p) else {
            continue;
        };
        let col = style::rgb(ride.color);
        let b = &ride.from;
        let r = v.rect_world(b.min.x, b.min.z, b.max.x, b.max.z);
        let edge = Stroke::new(1.5, col.lerp_to_gamma(Color32::BLACK, 0.4));
        painter.rect(r, 2.0, col.gamma_multiply(0.75), edge, StrokeKind::Inside);
        let way: Vec<Pos2> = ride.way.iter().map(|p| v.to_screen(p.x, p.z)).collect();
        if let Some(end) = way.last() {
            painter.circle_filled(*end, 4.0, edge.color);
        }
        painter.add(egui::Shape::line(way, Stroke::new(2.0, edge.color)));
    }

    // Openings: a bar across the gap.
    for p in &ed.level.pieces {
        if let Piece::Opening(o) = p
            && on_floor(p)
            && let Some(b) = piece_bounds(&ed.level, p)
        {
            let r = v.rect_world(b.min.x, b.min.z, b.max.x, b.max.z);
            let col = if o.sill > ed.level.player.step {
                Color32::from_rgb(110, 170, 240)
            } else {
                Color32::from_rgb(250, 250, 250)
            };
            let r = if o.side.along_z() {
                Rect::from_center_size(r.center(), Vec2::new(r.width(), 3.0))
            } else {
                Rect::from_center_size(r.center(), Vec2::new(3.0, r.height()))
            };
            painter.rect_filled(r, 0.0, col);
        }
    }

    // The route and play trails.
    if let Some(route) = &ed.report.route {
        let line = Stroke::new(3.0, style::ROUTE.gamma_multiply(fresh));
        for part in shown_parts(&route.points, line_shown) {
            let pts = part.iter().map(|p| v.to_screen(p[0], p[2])).collect();
            painter.add(egui::Shape::line(pts, line));
        }
    }
    for trail in ed.trails.iter().filter(|_| trails) {
        let points: Vec<[f32; 3]> = trail.iter().map(|p| p.to_array()).collect();
        for part in shown_parts(&points, line_shown) {
            let pts = part.iter().map(|p| v.to_screen(p[0], p[2])).collect();
            painter.add(egui::Shape::line(pts, Stroke::new(2.0, style::TRAIL)));
        }
    }

    // Markers and notes.
    for p in ed.level.pieces.iter().filter(|p| on_floor(p)) {
        match p {
            Piece::Marker(m) => {
                let c = v.to_screen(m.x, m.z);
                let r = (ed.level.player.radius * v.scale).max(5.0);
                painter.circle(
                    c,
                    r,
                    color(m.marker.color(), 1.0),
                    Stroke::new(1.5, Color32::from_gray(30)),
                );
                let a = m.facing.to_radians();
                let tip = c + Vec2::new(a.sin(), -a.cos()) * r * 1.8;
                painter.line_segment([c, tip], Stroke::new(2.0, Color32::from_gray(30)));
            }
            Piece::Lamp(l) => {
                let c = v.to_screen(l.x, l.z);
                painter.circle(
                    c,
                    (0.15 * v.scale).clamp(2.5, 6.0),
                    color(l.color, 1.0),
                    Stroke::new(1.0, Color32::from_gray(30)),
                );
                if l.beam > 0.0 {
                    let way = l.direction() * v.scale;
                    let line = Stroke::new(1.0, look.muted);
                    painter.line_segment([c, c + Vec2::new(way.x, way.z)], line);
                }
            }
            Piece::Note(n) => {
                let c = v.to_screen(n.x, n.z);
                painter.rect(
                    Rect::from_center_size(c, Vec2::splat(12.0)),
                    2.0,
                    Color32::from_rgb(255, 220, 50),
                    Stroke::new(1.0, Color32::from_rgb(90, 64, 0)),
                    StrokeKind::Inside,
                );
            }
            _ => {}
        }
    }

    // Selection outlines and resize handles.
    for name in &ed.selection {
        if let Some(p) = ed.level.get(name)
            && let Some(b) = piece_bounds(&ed.level, p)
        {
            let r = v.rect_world(b.min.x, b.min.z, b.max.x, b.max.z).expand(2.0);
            painter.rect_stroke(r, 0.0, Stroke::new(2.0, look.select), StrokeKind::Outside);
        }
    }
    let handles = resize_handles(ed, &v);
    for (grip, p) in &handles {
        if *grip == Grip::To {
            painter.circle(*p, 6.0, Color32::WHITE, Stroke::new(2.0, look.select));
            continue;
        }
        painter.rect(
            Rect::from_center_size(*p, Vec2::splat(9.0)),
            1.0,
            Color32::WHITE,
            Stroke::new(1.5, look.select),
            StrokeKind::Inside,
        );
    }

    // Names.
    let font = egui::FontId::proportional(13.0);
    let label = |at: Pos2, text: String, col: Color32| {
        let galley = painter.layout(text, font.clone(), col, f32::INFINITY);
        let r = Rect::from_center_size(at, galley.size()).expand(2.0);
        painter.rect_filled(r, 2.0, look.label);
        painter.galley(r.min + Vec2::splat(2.0), galley, col);
    };
    // Stairs from the floor below arrive here.
    if let Some(f) = shown {
        for p in ed.floors.ways_down(&ed.level, f) {
            if let Some(b) = piece_bounds(&ed.level, p) {
                let r = v.rect_world(b.min.x, b.min.z, b.max.x, b.max.z);
                dashed(&painter, r, Stroke::new(1.5, look.select));
                let text = format!("Down to {}", ed.floors.list()[f - 1].name);
                label(r.center_bottom() + Vec2::new(0.0, 12.0), text, look.select);
            }
        }
    }
    for p in ed.level.pieces.iter().filter(|p| on_floor(p)) {
        let text = match p {
            _ if let Some(to) = ed.floors.way_up(p) => {
                format!("Up to {}", ed.floors.list()[to].name)
            }
            Piece::Room(r) => format!("{}\n{}×{} m", r.name, r.w, r.d),
            Piece::Marker(m) => m.name.clone(),
            Piece::Opening(_) | Piece::Lamp(_) | Piece::Note(_) => continue,
            // The names of very many pieces would hide the level.
            _ if ed.level.pieces.len() > MOST_NAMED => continue,
            other if v.scale > 14.0 => other.name().to_string(),
            _ => continue,
        };
        let Some(b) = piece_bounds(&ed.level, p) else {
            continue;
        };
        if ed.cut.is_some_and(|c| b.min.y >= c) {
            continue;
        }
        let at = match p {
            Piece::Room(r) => v.to_screen(r.x, r.z - r.d / 2.0) + Vec2::new(0.0, 22.0),
            Piece::Marker(m) => {
                v.to_screen(m.x, m.z)
                    + Vec2::new(0.0, (ed.level.player.radius * v.scale).max(5.0) + 10.0)
            }
            _ => {
                // Above the middle of the handles, which would hide it.
                let handles = matches!(ed.tool, Tool::Move | Tool::Scale)
                    && ed.selection.iter().any(|n| n == p.name());
                let up = if handles { -22.0 } else { 0.0 };
                v.to_screen(b.center().x, b.center().z) + Vec2::new(0.0, up)
            }
        };
        label(at, text, look.text);
    }

    // Numbered problems, as in the problems list.
    for (i, p) in ed.report.problems.iter().enumerate() {
        let Some(at) = p.at.filter(|at| height_shown(at[1])) else {
            continue;
        };
        let c = v.to_screen(at[0], at[2]);
        let col = match p.severity {
            Severity::Error => style::ERROR_MARK,
            Severity::Warning => style::WARNING_MARK,
            Severity::Info => style::INFO_MARK,
        };
        painter.circle_filled(c, 9.0, col.gamma_multiply(fresh));
        painter.text(
            c,
            egui::Align2::CENTER_CENTER,
            (i + 1).to_string(),
            egui::FontId::proportional(12.0),
            Color32::WHITE,
        );
    }

    // A rectangle being drawn out.
    if let Some(PlanDrag::Create { start, .. }) = &ed.plan_drag
        && let Some(cur) = resp.hover_pos().or(ui.input(|i| i.pointer.latest_pos()))
    {
        let (a, b) = snapped_rect(ed, *start, v.to_world(cur));
        let r = v.rect_world(a.x, a.y, b.x, b.y);
        painter.rect(
            r,
            0.0,
            look.select.gamma_multiply(0.15),
            Stroke::new(1.5, look.select),
            StrokeKind::Inside,
        );
        painter.text(
            r.right_bottom() + Vec2::new(4.0, 4.0),
            egui::Align2::LEFT_TOP,
            {
                let cm = |v: f32| (v * 100.0).round() / 100.0;
                format!("{} × {} m", cm(b.x - a.x), cm(b.y - a.y))
            },
            egui::FontId::proportional(13.0),
            look.text,
        );
    }

    // The scale, bottom right.
    let len = nice_length(110.0 / v.scale);
    let px = len * v.scale;
    let y = rect.bottom() - 14.0;
    let x1 = rect.right() - 16.0;
    painter.line_segment(
        [Pos2::new(x1 - px, y), Pos2::new(x1, y)],
        Stroke::new(3.0, look.text),
    );
    painter.text(
        Pos2::new(x1 - px / 2.0, y - 4.0),
        egui::Align2::CENTER_BOTTOM,
        format!("{len} m"),
        egui::FontId::proportional(12.0),
        look.text,
    );
    // North arrow, top right.
    let tip = rect.right_top() + Vec2::new(-20.0, 30.0);
    painter.add(egui::Shape::convex_polygon(
        vec![tip, tip + Vec2::new(6.0, 16.0), tip + Vec2::new(-6.0, 16.0)],
        look.text,
        Stroke::NONE,
    ));
    painter.text(
        tip + Vec2::new(0.0, 18.0),
        egui::Align2::CENTER_TOP,
        "N",
        egui::FontId::proportional(12.0),
        look.text,
    );

    let lens = Lens::Top {
        rect,
        center: v.center,
        scale: v.scale,
    };
    interact(ui, &resp, ed, &v, &lens, &handles);

    let held = match &ed.plan_drag {
        Some(PlanDrag::Grab(grab)) => Some(grab),
        _ => None,
    };
    let mouse = ui.input(|i| i.pointer.latest_pos());
    // A square handle under the mouse wins, so the arrows do not light up.
    let on_square = |p: &Pos2| handles.iter().any(|(_, h)| h.distance(*p) < 8.0);
    let over = resp.hover_pos().filter(|p| !on_square(p));
    gizmo::paint(&painter, ed, &lens, held, over.or(held.and(mouse)));
    if matches!(
        ed.plan_drag,
        Some(PlanDrag::Grab(_) | PlanDrag::Resize { .. })
    ) {
        gizmo::paint_words(&painter, ed, mouse, &look);
    }
    if let (Some(PlanDrag::Box(from)), Some(to)) = (&ed.plan_drag, mouse) {
        gizmo::paint_box(&painter, *from, to, &look);
    }
}

fn interact(
    ui: &egui::Ui,
    resp: &egui::Response,
    ed: &mut Editor,
    v: &View,
    lens: &Lens,
    handles: &[(Grip, Pos2)],
) {
    // Zoom about the pointer.
    if resp.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0
            && let Some(p) = resp.hover_pos()
        {
            let before = v.to_world(p);
            let k = (scroll * 0.0025).exp();
            ed.plan.scale = (ed.plan.scale * k).clamp(1.0, 400.0);
            let d = p - v.rect.center();
            ed.plan.center = before - V2::new(d.x, d.y) / ed.plan.scale;
        }
    }
    let pointer = ui.input(|i| i.pointer.clone());
    let (shift, alt) = ui.input(|i| (i.modifiers.shift, i.modifiers.alt));
    let world = |p: Pos2| v.to_world(p);

    // Panning with the middle or right button, or with Alt; zooming with
    // Alt and the right button.
    if alt && resp.drag_started_by(egui::PointerButton::Secondary) {
        ed.plan_drag = Some(PlanDrag::Zoom);
    } else if (alt && resp.drag_started_by(egui::PointerButton::Primary))
        || resp.drag_started_by(egui::PointerButton::Middle)
        || resp.drag_started_by(egui::PointerButton::Secondary)
    {
        ed.plan_drag = Some(PlanDrag::Pan);
    }
    if let Some(PlanDrag::Pan) = ed.plan_drag {
        let d = pointer.delta();
        ed.plan.center -= V2::new(d.x, d.y) / ed.plan.scale;
        if !pointer.any_down() {
            ed.plan_drag = None;
        }
        return;
    }
    if let Some(PlanDrag::Zoom) = ed.plan_drag {
        let d = pointer.delta();
        ed.plan.scale = (ed.plan.scale * ((d.x - d.y) * 0.006).exp()).clamp(1.0, 400.0);
        if !pointer.any_down() {
            ed.plan_drag = None;
        }
        return;
    }

    if resp.drag_started_by(egui::PointerButton::Primary)
        && let Some(p) = pointer.press_origin()
    {
        let w = world(p);
        if ed.tool.drags_area() {
            ed.plan_drag = Some(PlanDrag::Create {
                tool: ed.tool,
                start: w,
            });
        } else if ed.tool.is_hand() {
            if let Some((grip, _)) = handles.iter().find(|(_, hp)| hp.distance(p) < 8.0).copied() {
                let name = ed.selection[0].clone();
                ed.begin_drag(&format!("Resize {name}"));
                ed.plan_drag = Some(PlanDrag::Resize { name, grip });
            } else {
                ed.plan_drag = Some(match grab(ed, lens, p, w, shift) {
                    Some(grab) => PlanDrag::Grab(grab),
                    None => PlanDrag::Box(p),
                });
            }
        }
    }

    let cur = pointer.latest_pos().map(world);
    match ed.plan_drag.clone() {
        Some(PlanDrag::Grab(grab)) => {
            if let Some(p) = pointer.latest_pos() {
                let to_corner = ui.input(|i| i.key_down(egui::Key::V));
                gizmo::drag(ed, lens, &grab, p, to_corner);
            }
            if !pointer.primary_down() {
                ed.end_drag();
                ed.plan_drag = None;
            }
        }
        Some(PlanDrag::Box(from)) if !pointer.primary_down() => {
            ed.plan_drag = None;
            if let Some(to) = pointer.latest_pos() {
                let r = Rect::from_two_pos(from, to);
                if !gizmo::box_corners(ed, lens, r, shift) {
                    let names = gizmo::in_box(ed, lens, r);
                    ed.select_box(names, shift);
                }
            }
        }
        Some(PlanDrag::Resize { name, grip }) => {
            if let Some(c) = cur
                && let Some(cmd) = resize_command(ed, &name, grip, c)
            {
                ed.drag_to(&[cmd]);
                let says = ed.level.get(&name).map(gizmo::say_size);
                ed.drag_says(says.filter(|_| grip != Grip::To).unwrap_or_default(), None);
            }
            if !pointer.primary_down() {
                ed.end_drag();
                ed.plan_drag = None;
            }
        }
        Some(PlanDrag::Create { tool, start }) if !pointer.primary_down() => {
            ed.plan_drag = None;
            if let Some(c) = cur {
                create_area(ed, tool, start, c);
            }
        }
        _ => {}
    }

    if resp.clicked_by(egui::PointerButton::Primary)
        && let Some(p) = resp.interact_pointer_pos()
    {
        let w = world(p);
        match ed.tool {
            _ if !alt && gizmo::click_corner(ed, lens, p, shift) => {}
            _ if alt || gizmo::hit(ed, lens, p).is_some() => {}
            t if t.is_hand() => {
                let hit = ed.piece_at_plan(w.x, w.y);
                ed.click(hit.as_deref(), shift);
            }
            t if t.drags_area() => create_area(ed, t, w, w),
            t => create_point(ed, t, w),
        }
    }
}

/// Takes hold of the handle or the piece at `p`, if a drag there moves
/// something.
fn grab(ed: &mut Editor, lens: &Lens, p: Pos2, w: V2, shift: bool) -> Option<Grab> {
    if let Some(handle) = gizmo::hit(ed, lens, p) {
        return gizmo::grab(ed, lens, handle, p, shift);
    }
    if ed.tool != Tool::Move {
        return None;
    }
    let hit = ed.piece_at_plan(w.x, w.y)?;
    if !ed.selection.contains(&hit) {
        // The floor of a room is where a box around things in it begins.
        if matches!(ed.level.get(&hit), Some(Piece::Room(_))) {
            return None;
        }
        ed.select(Some(&hit), shift);
    }
    gizmo::grab_pieces(ed, lens, 0.0, p, shift)
}

/// The two corners of a rectangle drawn from `a` to `b`, on the grid.
fn snapped_rect(ed: &Editor, a: V2, b: V2) -> (V2, V2) {
    let g = ed.step();
    let lo = a.min(b);
    let hi = a.max(b);
    let lo = V2::new(snap(lo.x, g), snap(lo.y, g));
    let hi = V2::new(snap(hi.x, g), snap(hi.y, g));
    (lo, hi)
}

fn create_area(ed: &mut Editor, tool: Tool, a: V2, b: V2) {
    let (lo, hi) = snapped_rect(ed, a, b);
    let mut size = hi - lo;
    let click = size.x < ed.level.grid * 2.0 || size.y < ed.level.grid * 2.0;
    let default = match tool {
        Tool::Room => V2::new(8.0, 8.0),
        Tool::Ramp => V2::new(2.0, 4.0),
        Tool::Stairs => V2::new(2.0, 5.0),
        Tool::Cut | Tool::Brush | Tool::JumpPad | Tool::Lift => V2::new(2.0, 2.0),
        Tool::Curve => V2::new(4.0, 2.0),
        Tool::Teleporter => V2::new(1.5, 0.5),
        _ => V2::new(1.0, 1.0),
    };
    let center = if click {
        size = default;
        let g = ed.step();
        V2::new(snap(a.x, g), snap(a.y, g))
    } else {
        (lo + hi) / 2.0
    };
    let floor = ed.ground_at(center.x, center.y);
    let storey = ed.floor_shown().map(|f| &ed.floors.list()[f..]);
    // Ramps and stairs climb along their longer side, northward or east.
    let up = if size.y >= size.x {
        Dir::North
    } else {
        Dir::East
    };
    let piece = match tool {
        Tool::Room => Piece::Room(Room {
            x: center.x,
            z: center.y,
            w: size.x,
            d: size.y,
            // On the floor itself, even over a block.
            y: match (storey, ed.cut) {
                (Some(s), _) => s[0].y,
                (None, Some(c)) => snap((c - 1.5).max(0.0), 0.25),
                (None, None) => 0.0,
            },
            ..Room::default()
        }),
        Tool::Block => Piece::Block(Block {
            x: center.x,
            z: center.y,
            w: size.x,
            d: size.y,
            y: floor,
            ..Block::default()
        }),
        Tool::Ramp => Piece::Ramp(Ramp {
            x: center.x,
            z: center.y,
            w: size.x,
            d: size.y,
            y: floor,
            up,
            ..Ramp::default()
        }),
        Tool::Stairs => Piece::Stairs(Stairs {
            x: center.x,
            z: center.y,
            w: size.x,
            d: size.y,
            y: floor,
            // Up to the next floor, if there is one.
            h: storey
                .and_then(|s| s.get(1))
                .map(|next| next.y - floor)
                .filter(|h| *h > 0.0)
                .unwrap_or(2.5),
            up,
            ..Stairs::default()
        }),
        Tool::Cut => Piece::Cut(Cut {
            x: center.x,
            z: center.y,
            w: size.x,
            d: size.y,
            y: floor - 0.5,
            h: 1.0,
            ..Cut::default()
        }),
        Tool::Brush => {
            let (hx, hz) = (size.x / 2.0, size.y / 2.0);
            Piece::Brush(Brush {
                x: center.x,
                y: floor,
                z: center.y,
                points: Brush::prism(&[[-hx, -hz], [hx, -hz], [hx, hz], [-hx, hz]], 2.0),
                ..Brush::default()
            })
        }
        Tool::Curve => {
            // The usual arch, stretched to the footprint.
            let mut arch = Curve {
                x: center.x,
                y: floor,
                z: center.y,
                ..Curve::default()
            };
            for p in &mut arch.points {
                *p = [
                    p[0] * size.x / 4.0,
                    p[1] * size.x / 4.0,
                    p[2] * size.y / 2.0,
                ];
            }
            Piece::Curve(arch)
        }
        Tool::Lift => {
            let up = storey.and_then(|s| s.get(1)).map(|next| next.y - floor);
            Piece::Lift(Lift {
                x: center.x,
                y: floor,
                z: center.y,
                w: size.x,
                d: size.y,
                to_x: center.x,
                // Its top level with the next floor, if there is one.
                to_y: floor + up.map_or(3.0, |up| up - Lift::default().h).max(0.25),
                to_z: center.y,
                ..Lift::default()
            })
        }
        Tool::JumpPad => Piece::JumpPad(JumpPad {
            x: center.x,
            y: floor,
            z: center.y,
            w: size.x,
            d: size.y,
            to_x: center.x,
            to_y: floor + 5.0,
            to_z: center.y - 4.0,
            ..JumpPad::default()
        }),
        Tool::Teleporter => Piece::Teleporter(Teleporter {
            x: center.x,
            y: floor,
            z: center.y,
            w: size.x,
            d: size.y,
            to_x: center.x,
            to_y: floor,
            to_z: center.y + size.y / 2.0 + 4.0,
            ..Teleporter::default()
        }),
        _ => return,
    };
    ed.seal();
    if ed.run(
        &format!("Add {}", piece.kind()),
        vec![Command::Add {
            piece,
            inside: None,
        }],
    ) {
        ed.put_down();
    }
}

fn create_point(ed: &mut Editor, tool: Tool, w: V2) {
    let g = ed.step();
    let (x, z) = (snap(w.x, g), snap(w.y, g));
    let floor = ed.ground_at(x, z);
    let piece = match tool {
        Tool::Pillar => Piece::Pillar(Pillar {
            x,
            z,
            y: floor,
            ..Pillar::default()
        }),
        Tool::Marker(t) => Piece::Marker(Marker {
            name: ed.level.unique_name(&format!("{}_1", t.name())),
            marker: t,
            x,
            z,
            // A camera marker is where the lens is.
            y: match t {
                MarkerType::Camera => floor + ed.level.player.eye,
                _ => floor,
            },
            ..Marker::default()
        }),
        Tool::Lamp => Piece::Lamp(Lamp {
            x,
            z,
            y: floor + 2.5,
            ..Lamp::default()
        }),
        Tool::Note => Piece::Note(Note {
            x,
            z,
            y: floor + 1.5,
            text: "New note".into(),
            author: "designer".into(),
            ..Note::default()
        }),
        Tool::Opening => {
            let Some((room, side, offset)) = nearest_wall(ed, w) else {
                ed.say("Click on a room's wall to put a door there.");
                return;
            };
            Piece::Opening(Opening {
                room,
                side,
                offset,
                ..Opening::default()
            })
        }
        _ => return,
    };
    ed.seal();
    if ed.run(
        &format!("Add {}", piece.kind()),
        vec![Command::Add {
            piece,
            inside: None,
        }],
    ) {
        ed.put_down();
    }
}

/// The room wall nearest to `w` (within a metre), and where along it.
fn nearest_wall(ed: &Editor, w: V2) -> Option<(String, Dir, f32)> {
    let mut best: Option<(f32, String, Dir, f32)> = None;
    for p in &ed.level.pieces {
        let Piece::Room(r) = p else { continue };
        if !r.walls || !ed.on_floor(p) {
            continue;
        }
        for side in Dir::ALL {
            let (dist, along, half) = match side {
                Dir::North => ((w.y - (r.z - r.d / 2.0)).abs(), w.x - r.x, r.w / 2.0),
                Dir::South => ((w.y - (r.z + r.d / 2.0)).abs(), w.x - r.x, r.w / 2.0),
                Dir::West => ((w.x - (r.x - r.w / 2.0)).abs(), w.y - r.z, r.d / 2.0),
                Dir::East => ((w.x - (r.x + r.w / 2.0)).abs(), w.y - r.z, r.d / 2.0),
            };
            if dist < 1.0 && along.abs() < half && best.as_ref().is_none_or(|b| dist < b.0) {
                best = Some((dist, r.name.clone(), side, snap(along, ed.level.grid)));
            }
        }
    }
    best.map(|(_, n, s, o)| (n, s, o))
}

/// Handles on the edges and corners of the one selected piece, and at the
/// other end of one that carries the player.
fn resize_handles(ed: &Editor, v: &View) -> Vec<(Grip, Pos2)> {
    if !matches!(ed.tool, Tool::Move | Tool::Scale) {
        return Vec::new();
    }
    let [name] = ed.selection.as_slice() else {
        return Vec::new();
    };
    let Some(p) = ed.level.get(name) else {
        return Vec::new();
    };
    let mut out: Vec<(Grip, Pos2)> = Vec::new();
    // First, as it wins where two are at one place.
    if let Some(ride) = ride(&ed.level, p) {
        out.push((Grip::To, v.to_screen(ride.to.x, ride.to.z)));
    }
    if let Piece::Brush(b) = p {
        for (i, c) in b.corners().iter().enumerate() {
            // One for all the corners above each other.
            let at = v.to_screen(c.x, c.z);
            if !out.iter().any(|(_, o)| o.distance(at) < 0.5) {
                out.push((Grip::Corner(i), at));
            }
        }
    }
    let Some((x0, z0, x1, z1)) = footprint(p) else {
        return out;
    };
    for ex in [-1i8, 0, 1] {
        for ez in [-1i8, 0, 1] {
            if ex == 0 && ez == 0 {
                continue;
            }
            let x = match ex {
                -1 => x0,
                1 => x1,
                _ => (x0 + x1) / 2.0,
            };
            let z = match ez {
                -1 => z0,
                1 => z1,
                _ => (z0 + z1) / 2.0,
            };
            out.push((Grip::Side(ex, ez), v.to_screen(x, z)));
        }
    }
    out
}

/// A piece's footprint (x0, z0, x1, z1) from its centre and size.
fn footprint(p: &Piece) -> Option<(f32, f32, f32, f32)> {
    let (x, z, w, d) = match p {
        Piece::Room(r) => (r.x, r.z, r.w, r.d),
        Piece::Block(r) => (r.x, r.z, r.w, r.d),
        Piece::Ramp(r) => (r.x, r.z, r.w, r.d),
        Piece::Stairs(r) => (r.x, r.z, r.w, r.d),
        Piece::Cut(r) => (r.x, r.z, r.w, r.d),
        Piece::Lift(r) => (r.x, r.z, r.w, r.d),
        Piece::JumpPad(r) => (r.x, r.z, r.w, r.d),
        Piece::Teleporter(r) => (r.x, r.z, r.w, r.d),
        _ => return None,
    };
    Some((x - w / 2.0, z - d / 2.0, x + w / 2.0, z + d / 2.0))
}

fn resize_command(ed: &Editor, name: &str, grip: Grip, cur: V2) -> Option<Command> {
    let before = &ed.drag.as_ref()?.before;
    let p = before.get(name)?;
    let set = |fields: serde_json::Value| {
        Some(Command::Set {
            name: name.to_string(),
            fields: fields.as_object()?.clone(),
        })
    };
    let step = ed.step();
    let (ex, ez) = match (grip, p) {
        (Grip::Side(ex, ez), _) => (ex, ez),
        (Grip::To, _) => {
            return set(
                serde_json::json!({ "to_x": snap(cur.x, step), "to_z": snap(cur.y, step) }),
            );
        }
        (Grip::Corner(i), Piece::Brush(b)) => {
            let from = *b.points.get(i)?;
            let to = [snap(cur.x, step) - b.x, snap(cur.y, step) - b.z];
            let mut points = b.points.clone();
            for q in &mut points {
                if (q[0] - from[0]).abs() < 1e-3 && (q[2] - from[2]).abs() < 1e-3 {
                    (q[0], q[2]) = (to[0], to[1]);
                }
            }
            return set(serde_json::json!({ "points": points }));
        }
        _ => return None,
    };
    let (mut x0, mut z0, mut x1, mut z1) = footprint(p)?;
    let g = step;
    let min = g.max(0.25);
    match ex {
        -1 => x0 = snap(cur.x, g).min(x1 - min),
        1 => x1 = snap(cur.x, g).max(x0 + min),
        _ => {}
    }
    match ez {
        -1 => z0 = snap(cur.y, g).min(z1 - min),
        1 => z1 = snap(cur.y, g).max(z0 + min),
        _ => {}
    }
    let mut fields = serde_json::Map::new();
    fields.insert("x".into(), ((x0 + x1) / 2.0).into());
    fields.insert("z".into(), ((z0 + z1) / 2.0).into());
    fields.insert("w".into(), (x1 - x0).into());
    fields.insert("d".into(), (z1 - z0).into());
    Some(Command::Set {
        name: name.to_string(),
        fields,
    })
}

fn grid(painter: &egui::Painter, v: &View, look: &Look) {
    let r = v.rect;
    let a = v.to_world(r.min);
    let b = v.to_world(r.max);
    let step = if v.scale >= 10.0 { 1.0 } else { 5.0 };
    let (minor, major) = (look.plan_minor, look.plan_major);
    let mut x = (a.x / step).floor() * step;
    while x <= b.x {
        let c = if (x / 5.0).round() * 5.0 == x {
            major
        } else {
            minor
        };
        let sx = v.to_screen(x, 0.0).x;
        painter.line_segment(
            [Pos2::new(sx, r.top()), Pos2::new(sx, r.bottom())],
            Stroke::new(1.0, c),
        );
        x += step;
    }
    let mut z = (a.y / step).floor() * step;
    while z <= b.y {
        let c = if (z / 5.0).round() * 5.0 == z {
            major
        } else {
            minor
        };
        let sy = v.to_screen(0.0, z).y;
        painter.line_segment(
            [Pos2::new(r.left(), sy), Pos2::new(r.right(), sy)],
            Stroke::new(1.0, c),
        );
        z += step;
    }
    // The origin.
    let o = v.to_screen(0.0, 0.0);
    if r.contains(o) {
        painter.line_segment(
            [o - Vec2::X * 6.0, o + Vec2::X * 6.0],
            Stroke::new(1.5, major),
        );
        painter.line_segment(
            [o - Vec2::Y * 6.0, o + Vec2::Y * 6.0],
            Stroke::new(1.5, major),
        );
    }
}

fn dashed(painter: &egui::Painter, r: Rect, line: Stroke) {
    painter.extend(dashes(r, line));
}

fn dashes(r: Rect, line: Stroke) -> Vec<egui::Shape> {
    let corners = [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
        r.left_top(),
    ];
    egui::Shape::dashed_line(&corners, line, 6.0, 4.0)
}

fn chevron(out: &mut Vec<egui::Shape>, r: Rect, up: Dir, col: Color32) {
    let (dx, dz) = up.vector();
    let d = Vec2::new(dx, dz) * (r.width().min(r.height()) * 0.25).max(4.0);
    let side = Vec2::new(-d.y, d.x) * 0.6;
    for k in [-0.6f32, 0.2] {
        let base = r.center() + d * k;
        let tip = base + d * 0.6;
        out.push(egui::Shape::line(
            vec![base + side, tip, base - side],
            Stroke::new(1.5, col),
        ));
    }
}

fn nice_length(target: f32) -> f32 {
    [0.5f32, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0]
        .into_iter()
        .min_by(|a, b| (a - target).abs().total_cmp(&(b - target).abs()))
        .unwrap()
}

/// The world point under the pointer, at ground height, for tools that
/// need one (unused outside this module for now).
#[allow(dead_code)]
pub fn ground(v: V2) -> Vec3 {
    Vec3::new(v.x, 0.0, v.y)
}

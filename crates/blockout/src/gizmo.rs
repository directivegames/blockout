//! The handles on the selection: arrows to move it (W), a ring to turn it
//! (E), and bars to scale it (R). The same in the 3D view and in the view
//! from above: a [`Lens`] tells where things are on the screen.

use blockout_core::command::Command;
use blockout_core::geom::piece_bounds;
use blockout_core::level::{Piece, snap};
use blockout_core::shape::{self, Side};
use blockout_core::transform::{corners, goes_with_room, pivot};
use blockout_render::Camera;
use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, Vec2};
use glam::{Vec2 as V2, Vec3};

use crate::editor::{Editor, Tool};
use crate::style::Look;

/// How long the arrows are, and how large the ring is, in points.
const LENGTH: f32 = 78.0;
/// How near the mouse must be to a handle.
const NEAR: f32 = 8.0;
/// How near a corner must be to snap to it.
const CORNER_NEAR: f32 = 26.0;

const AXES: [Vec3; 3] = [Vec3::X, Vec3::Y, Vec3::Z];
/// Red, green and blue for x, y and z, as in other 3D programs.
const COLORS: [Color32; 3] = [
    Color32::from_rgb(232, 66, 60),
    Color32::from_rgb(92, 180, 48),
    Color32::from_rgb(56, 122, 240),
];
const HOT: Color32 = Color32::from_rgb(255, 208, 40);

/// How a view shows the level.
pub enum Lens {
    Eye { cam: Camera, rect: Rect },
    Top { rect: Rect, center: V2, scale: f32 },
}

impl Lens {
    pub fn to_screen(&self, p: Vec3) -> Option<Pos2> {
        match self {
            Lens::Eye { cam, rect } => {
                let n = cam.project(p, rect.aspect_ratio())?;
                Some(Pos2::new(
                    rect.left() + (n.x + 1.0) / 2.0 * rect.width(),
                    rect.top() + (1.0 - n.y) / 2.0 * rect.height(),
                ))
            }
            Lens::Top {
                rect,
                center,
                scale,
            } => {
                let d = (V2::new(p.x, p.z) - *center) * *scale;
                Some(rect.center() + Vec2::new(d.x, d.y))
            }
        }
    }

    /// The line of sight through a point of the screen.
    pub fn ray(&self, p: Pos2) -> (Vec3, Vec3) {
        match self {
            Lens::Eye { cam, rect } => {
                let n = V2::new(
                    (p.x - rect.left()) / rect.width() * 2.0 - 1.0,
                    1.0 - (p.y - rect.top()) / rect.height() * 2.0,
                );
                cam.ray(n, rect.aspect_ratio())
            }
            Lens::Top {
                rect,
                center,
                scale,
            } => {
                let d = p - rect.center();
                let at = *center + V2::new(d.x, d.y) / *scale;
                (Vec3::new(at.x, 1000.0, at.y), Vec3::NEG_Y)
            }
        }
    }

    /// Metres per point of the screen, at `at`.
    fn metres(&self, at: Vec3) -> f32 {
        match self {
            Lens::Eye { cam, rect } => {
                let depth = (at - cam.eye).dot(cam.forward()).max(0.05);
                depth * 2.0 * (cam.fov_y / 2.0).tan() / rect.height().max(1.0)
            }
            Lens::Top { scale, .. } => 1.0 / scale,
        }
    }

    fn on_plane(&self, p: Pos2, height: f32) -> Option<Vec3> {
        let (o, d) = self.ray(p);
        if d.y.abs() < 1e-4 {
            return None;
        }
        let t = (height - o.y) / d.y;
        (t > 0.0).then(|| o + d * t)
    }

    /// How far along `axis` from `from` the mouse is.
    fn along(&self, p: Pos2, from: Vec3, axis: Vec3) -> Option<f32> {
        let (o, d) = self.ray(p);
        let w = from - o;
        let b = axis.dot(d);
        let denom = 1.0 - b * b;
        (denom > 1e-4).then(|| (b * d.dot(w) - axis.dot(w)) / denom)
    }

    /// Clockwise degrees from north of the mouse around `pivot`.
    fn angle(&self, p: Pos2, pivot: Vec3) -> Option<f32> {
        let d = self.on_plane(p, pivot.y)? - pivot;
        Some(d.x.atan2(-d.z).to_degrees())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    /// Along x, y or z.
    Axis(usize),
    /// Across the floor, or larger every way.
    Middle,
    Ring,
    /// A corner, by its place in [`shape::points`].
    Corner(usize),
    /// A side, by its place in [`shape::sides`].
    Side(usize),
}

/// A drag of a handle, or of a piece itself.
#[derive(Debug, Clone)]
pub struct Grab {
    tool: Tool,
    handle: Handle,
    pivot: Vec3,
    from: Pos2,
    /// Where the mouse was: along the axis, or around the ring.
    start: f32,
    /// Where it was on the floor.
    floor: Vec3,
    /// The corner of the selection nearest to the mouse, to snap by.
    corner: Vec3,
    /// The size of the selection before.
    size: Vec3,
    names: Vec<String>,
    /// The corners that are dragged, where they were. Without any, whole
    /// pieces are.
    corners: Vec<[f32; 3]>,
    /// The way that a side goes: straight out.
    way: Vec3,
}

/// What a click on the corners of a piece, or a drag from them, is about.
fn meant(ed: &Editor, lens: &Lens, handle: Handle) -> Vec<usize> {
    let Some((piece, points)) = ed.shape() else {
        return Vec::new();
    };
    match handle {
        // Those at the same place too, and from above those over it.
        Handle::Corner(i) => {
            let flat = match lens {
                Lens::Eye { .. } => Vec3::ONE,
                Lens::Top { .. } => Vec3::new(1.0, 0.0, 1.0),
            };
            let near = |p: &Vec3| ((*p - points[i]) * flat).length() < 1e-3;
            (0..points.len()).filter(|&k| near(&points[k])).collect()
        }
        Handle::Side(i) => match shape::sides(piece).into_iter().nth(i) {
            Some(side) => side.corners,
            None => Vec::new(),
        },
        _ => ed.corners.clone(),
    }
}

/// A click with the corners in hand: chooses the corner or side there.
pub fn click_corner(ed: &mut Editor, lens: &Lens, p: Pos2, add: bool) -> bool {
    match hit(ed, lens, p) {
        Some(h @ (Handle::Corner(_) | Handle::Side(_))) => {
            let which = meant(ed, lens, h);
            ed.choose_corners(&which, add);
            true
        }
        _ => false,
    }
}

/// Chooses the corners in a rectangle on the screen. `false`: no corners are
/// in hand.
pub fn box_corners(ed: &mut Editor, lens: &Lens, r: Rect, add: bool) -> bool {
    let Some((_, points)) = ed.shape() else {
        return false;
    };
    let inside = |i: &usize| lens.to_screen(points[*i]).is_some_and(|p| r.contains(p));
    let mut which: Vec<usize> = (0..points.len()).filter(inside).collect();
    if add {
        which.retain(|i| !ed.corners.contains(i));
        ed.corners.extend(which);
    } else {
        ed.corners = which;
    }
    true
}

/// The sides that can be taken hold of in this view, by their place in
/// [`shape::sides`], with their middles.
fn sides_seen(piece: &Piece, points: &[Vec3], lens: &Lens) -> Vec<(usize, Side, Vec3)> {
    let sides = shape::sides(piece).into_iter().enumerate();
    sides
        .map(|(i, s)| {
            let mid = s.corners.iter().map(|&c| points[c]).sum::<Vec3>() / s.corners.len() as f32;
            (i, s, mid)
        })
        .filter(|(_, s, mid)| match lens {
            Lens::Eye { cam, .. } => {
                // Into a room one looks from inside.
                matches!(piece, Piece::Room(_)) || s.normal.dot(cam.eye - *mid) > 0.0
            }
            // From above, up and down cannot be dragged.
            Lens::Top { .. } => s.normal.y.abs() < 0.9,
        })
        .collect()
}

/// Where the handles are: the middle of the selection.
fn middle(ed: &Editor) -> Option<Vec3> {
    let mut all: Option<blockout_core::geom::Aabb> = None;
    for piece in ed.selection.iter().filter_map(|n| ed.level.get(n)) {
        if let Some(b) = piece_bounds(&ed.level, piece) {
            all = Some(all.map_or(b, |a| a.union(&b)));
        }
    }
    all.map(|b| b.center())
}

/// The size that scaling changes. One piece has its own; the size of several
/// is that of the box around them.
fn size(ed: &Editor) -> Option<Vec3> {
    let mut sized = ed
        .selection
        .iter()
        .filter_map(|n| ed.level.get(n)?.size())
        .peekable();
    sized.peek()?;
    if ed.selection.len() == 1 {
        return sized.next().map(Vec3::from);
    }
    ed.focus_box().map(|b| b.size())
}

/// The one opening that is selected, which stays in its wall.
fn lone_opening(ed: &Editor) -> Option<&blockout_core::level::Opening> {
    match ed.selection.as_slice() {
        [one] => match ed.level.get(one) {
            Some(Piece::Opening(o)) => Some(o),
            _ => None,
        },
        _ => None,
    }
}

/// The selected pieces that can turn. A door turns only with its room.
fn turning(ed: &Editor) -> Vec<String> {
    let own = |n: &&String| {
        !matches!(ed.level.get(n), Some(Piece::Opening(_)))
            || goes_with_room(&ed.level, n, &ed.selection)
    };
    ed.selection.iter().filter(own).cloned().collect()
}

/// The steps that a turn of the selection goes in, in degrees.
fn turn_step(ed: &Editor, names: &[String]) -> f32 {
    let free = names
        .iter()
        .filter_map(|n| ed.level.get(n))
        .all(Piece::turns_freely);
    match (free, ed.snapping) {
        (false, _) => 90.0,
        (true, true) => 15.0,
        (true, false) => 1.0,
    }
}

struct Shown {
    handle: Handle,
    /// The line on the screen that takes the mouse.
    line: Vec<Pos2>,
}

/// The handles for the tool in hand, those that win under the mouse first.
fn handles(ed: &Editor, lens: &Lens) -> Vec<Shown> {
    let mut out = Vec::new();
    let mut at = middle(ed);
    if ed.tool == Tool::Corners {
        let Some((piece, points)) = ed.shape() else {
            return out;
        };
        let spots = points.iter().enumerate();
        let spots = spots.map(|(i, p)| (Handle::Corner(i), *p));
        let sides = sides_seen(piece, &points, lens);
        let sides = sides.iter().map(|(i, _, mid)| (Handle::Side(*i), *mid));
        for (handle, p) in spots.chain(sides) {
            if let Some(p) = lens.to_screen(p) {
                let line = vec![p];
                out.push(Shown { handle, line });
            }
        }
        at = chosen_middle(ed, &points);
    }
    let Some(at) = at else { return out };
    let Some(c) = lens.to_screen(at) else {
        return out;
    };
    let long = lens.metres(at) * LENGTH;
    let door = lone_opening(ed);
    match ed.tool {
        Tool::Move | Tool::Scale | Tool::Corners => {
            let sizes = size(ed);
            if ed.tool == Tool::Scale && sizes.is_none() {
                return out;
            }
            if ed.tool != Tool::Corners {
                out.push(Shown {
                    handle: Handle::Middle,
                    line: vec![c],
                });
            }
            for (i, axis) in AXES.into_iter().enumerate() {
                if door.is_some_and(|o| i == if o.side.along_z() { 2 } else { 0 }) {
                    continue;
                }
                let Some(end) = lens.to_screen(at + axis * long) else {
                    continue;
                };
                // Seen from its end, an arrow cannot be dragged.
                if end.distance(c) > LENGTH * 0.2 {
                    out.push(Shown {
                        handle: Handle::Axis(i),
                        line: vec![c + (end - c) * 0.22, end],
                    });
                }
            }
        }
        Tool::Rotate if !turning(ed).is_empty() => {
            let ring = (0..=48).filter_map(|i| {
                let a = i as f32 / 48.0 * std::f32::consts::TAU;
                lens.to_screen(at + Vec3::new(a.sin(), 0.0, -a.cos()) * long)
            });
            out.push(Shown {
                handle: Handle::Ring,
                line: ring.collect(),
            });
        }
        _ => {}
    }
    out
}

fn chosen_middle(ed: &Editor, points: &[Vec3]) -> Option<Vec3> {
    let sum: Vec3 = ed.corners.iter().map(|&i| points[i]).sum();
    (!ed.corners.is_empty()).then(|| sum / ed.corners.len() as f32)
}

/// The handle under the mouse.
pub fn hit(ed: &Editor, lens: &Lens, p: Pos2) -> Option<Handle> {
    let far = |line: &[Pos2]| match line {
        [one] => one.distance(p),
        _ => line
            .windows(2)
            .map(|w| to_segment(p, w[0], w[1]))
            .fold(f32::INFINITY, f32::min),
    };
    handles(ed, lens)
        .into_iter()
        .map(|h| (far(&h.line), h.handle))
        .filter(|(d, _)| *d <= NEAR)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, h)| h)
}

fn to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Starts to drag a handle. With `copy`, copies of the pieces go along and
/// the pieces stay.
pub fn grab(ed: &mut Editor, lens: &Lens, handle: Handle, p: Pos2, copy: bool) -> Option<Grab> {
    if let Some((piece, points)) = ed.shape() {
        return grab_corners(ed, lens, handle, p, copy, piece.name().into(), points);
    }
    let at = middle(ed)?;
    let start = match handle {
        Handle::Axis(i) => lens.along(p, at, AXES[i])?,
        Handle::Ring => lens.angle(p, at)?,
        _ => 0.0,
    };
    begin(ed, lens, handle, at, start, p, copy)
}

/// Starts to drag corners of the piece `name`. With `add`, the one under the
/// mouse goes along with those chosen before.
fn grab_corners(
    ed: &mut Editor,
    lens: &Lens,
    handle: Handle,
    p: Pos2,
    add: bool,
    name: String,
    points: Vec<Vec3>,
) -> Option<Grab> {
    let which = meant(ed, lens, handle);
    let mut way = Vec3::ZERO;
    let mut pivot = chosen_middle(ed, &points).unwrap_or_default();
    let mut verb = "Move corners of";
    match handle {
        Handle::Corner(i) => pivot = points[i],
        Handle::Side(i) => {
            let sides = sides_seen(ed.level.get(&name)?, &points, lens);
            let (_, side, mid) = sides.into_iter().find(|s| s.0 == i)?;
            // From above it goes level, also a slanted one.
            way = match lens {
                Lens::Eye { .. } => side.normal,
                Lens::Top { .. } => (side.normal * Vec3::new(1.0, 0.0, 1.0)).normalize(),
            };
            pivot = mid;
            verb = "Drag a side of";
        }
        _ => {}
    }
    let start = match handle {
        Handle::Axis(i) => lens.along(p, pivot, AXES[i])?,
        Handle::Side(_) => lens.along(p, pivot, way)?,
        _ => 0.0,
    };
    let floor = match handle {
        Handle::Corner(_) => lens.on_plane(p, pivot.y)?,
        _ => pivot,
    };
    match handle {
        // One of those chosen takes the others along.
        Handle::Corner(i) if ed.corners.contains(&i) => {}
        Handle::Corner(_) => ed.choose_corners(&which, add),
        Handle::Side(_) => ed.corners = which,
        _ => {}
    }
    ed.begin_drag(&format!("{verb} {name}"));
    Some(Grab {
        tool: Tool::Corners,
        handle,
        pivot,
        from: p,
        start,
        floor,
        corner: pivot,
        size: Vec3::ONE,
        names: vec![name],
        corners: ed.corners.iter().map(|&i| points[i].to_array()).collect(),
        way,
    })
}

/// Starts to drag the selection itself across the floor, at `height`.
pub fn grab_pieces(ed: &mut Editor, lens: &Lens, height: f32, p: Pos2, copy: bool) -> Option<Grab> {
    let at = lens.on_plane(p, height)?;
    let mut grab = begin(ed, lens, Handle::Middle, at, 0.0, p, copy)?;
    grab.tool = Tool::Move;
    Some(grab)
}

fn begin(
    ed: &mut Editor,
    lens: &Lens,
    handle: Handle,
    pivot: Vec3,
    start: f32,
    from: Pos2,
    copy: bool,
) -> Option<Grab> {
    let floor = match lens.on_plane(from, pivot.y) {
        Some(p) => p,
        None if handle == Handle::Middle && ed.tool != Tool::Scale => return None,
        None => pivot,
    };
    let verb = match (copy, ed.tool) {
        (true, _) => "Duplicate",
        (_, Tool::Rotate) => "Rotate",
        (_, Tool::Scale) => "Scale",
        _ => "Move",
    };
    ed.begin_drag(&format!("{verb} {}", ed.selection.join(", ")));
    if copy {
        ed.copy_for_drag();
    }
    let near = |p: &Vec3| lens.to_screen(*p).map_or(f32::MAX, |s| s.distance(from));
    let corner = ed
        .selection
        .iter()
        .filter_map(|n| ed.level.get(n))
        .flat_map(|p| corners(&ed.level, p))
        .min_by(|a, b| near(a).total_cmp(&near(b)));
    Some(Grab {
        tool: ed.tool,
        handle,
        pivot,
        from,
        start,
        floor,
        corner: corner.unwrap_or(pivot),
        size: size(ed).unwrap_or(Vec3::ONE),
        names: match ed.tool {
            Tool::Rotate => turning(ed),
            _ => ed.selection.clone(),
        },
        corners: Vec::new(),
        way: Vec3::ZERO,
    })
}

/// The corner of another piece under the mouse, or of the same one, if only
/// some of its corners are dragged.
fn corner_under(ed: &Editor, lens: &Lens, grab: &Grab, p: Pos2) -> Option<Vec3> {
    let still = |c: &Vec3| !grab.corners.contains(&c.to_array());
    let own: Vec<Vec3> = match grab.names.as_slice() {
        [one] if !grab.corners.is_empty() => {
            let piece = ed.drag_base().get(one);
            let all = piece.map(shape::points).unwrap_or_default();
            all.into_iter().filter(still).collect()
        }
        _ => Vec::new(),
    };
    let others = ed.level.pieces.iter().filter(|q| {
        !ed.selection.iter().any(|n| n == q.name())
            && !matches!(q, Piece::Opening(_))
            && q.role().is_none_or(|r| ed.shows(r))
            // The view from above shows one floor.
            && (matches!(lens, Lens::Eye { .. }) || ed.on_floor(q))
    });
    others
        .flat_map(|q| corners(&ed.level, q))
        .chain(own)
        .filter_map(|c| Some((lens.to_screen(c)?.distance(p), c)))
        .filter(|(d, _)| *d < CORNER_NEAR)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, c)| c)
}

/// The mouse is at `p`: does to the level what the drag asks for. With
/// `to_corner`, pieces snap to the corners of others.
pub fn drag(ed: &mut Editor, lens: &Lens, grab: &Grab, p: Pos2, to_corner: bool) {
    match grab.tool {
        Tool::Rotate => turn(ed, lens, grab, p),
        Tool::Scale => resize(ed, lens, grab, p),
        _ => shift(ed, lens, grab, p, to_corner),
    }
}

fn shift(ed: &mut Editor, lens: &Lens, grab: &Grab, p: Pos2, to_corner: bool) {
    let step = ed.step();
    let corner = to_corner.then(|| corner_under(ed, lens, grab, p)).flatten();
    ed.snapped_to = corner;
    let by = match (grab.handle, corner) {
        (Handle::Axis(i), Some(c)) => AXES[i] * (c - grab.corner),
        (Handle::Axis(i), None) => {
            let Some(t) = lens.along(p, grab.pivot, AXES[i]) else {
                return;
            };
            AXES[i] * snap(t - grab.start, step)
        }
        (Handle::Side(_), Some(c)) => grab.way * (c - grab.corner).dot(grab.way),
        (Handle::Side(_), None) => {
            let Some(t) = lens.along(p, grab.pivot, grab.way) else {
                return;
            };
            grab.way * snap(t - grab.start, step)
        }
        (_, Some(c)) => {
            let by = c - grab.corner;
            // From above there is no telling which height is meant.
            match lens {
                Lens::Top { .. } => Vec3::new(by.x, 0.0, by.z),
                Lens::Eye { .. } => by,
            }
        }
        (_, None) => {
            let Some(at) = lens.on_plane(p, grab.pivot.y) else {
                return;
            };
            let d = at - grab.floor;
            Vec3::new(snap(d.x, step), 0.0, snap(d.z, step))
        }
    };
    if !grab.corners.is_empty() {
        let refused = ed.drag_to(&[Command::MoveCorners {
            name: grab.names[0].clone(),
            corners: grab.corners.clone(),
            by: by.to_array(),
        }]);
        let says = match grab.handle {
            Handle::Side(_) => {
                let t = tidy(by.dot(grab.way));
                format!("{} m {}", t.abs(), if t < 0.0 { "in" } else { "out" })
            }
            _ => say_way(by),
        };
        ed.drag_says(refused.unwrap_or(says), None);
        return;
    }
    let names = grab.names.clone();
    ed.drag_to(&[Command::Move {
        names,
        by: by.to_array(),
    }]);
    ed.drag_says(say_way(by), Some(by.to_array()));
}

fn turn(ed: &mut Editor, lens: &Lens, grab: &Grab, p: Pos2) {
    let Some(now) = lens.angle(p, grab.pivot) else {
        return;
    };
    let step = turn_step(ed, &grab.names);
    let by = (now - grab.start + 180.0).rem_euclid(360.0) - 180.0;
    let degrees = snap(by, step);
    ed.drag_to(&[Command::Rotate {
        names: grab.names.clone(),
        degrees,
        about: Some([grab.pivot.x, grab.pivot.z]),
    }]);
    ed.drag_says(format!("{degrees}°"), None);
}

fn resize(ed: &mut Editor, lens: &Lens, grab: &Grab, p: Pos2) {
    let step = ed.step();
    let least = step.max(0.05);
    let mut by = [1.0; 3];
    match grab.handle {
        Handle::Axis(i) => {
            let Some(t) = lens.along(p, grab.pivot, AXES[i]) else {
                return;
            };
            // Both sides move, by whole steps each; upward only the top.
            let sides = if i == 1 { 1.0 } else { 2.0 };
            let old = grab.size[i];
            if old <= 0.0 {
                return;
            }
            let new = (old + sides * snap(t - grab.start, step)).max(least);
            by[i] = new / old;
        }
        _ => {
            let old = grab.size.max_element();
            let k = 1.0 + (p.x - grab.from.x - (p.y - grab.from.y)) / 160.0;
            let new = (old + snap(old * k - old, step * 2.0)).max(least);
            by = [new / old; 3];
        }
    }
    let about = pivot(ed.drag_base(), &grab.names).map(|p| p.to_array());
    ed.drag_to(&[Command::Scale {
        names: grab.names.clone(),
        by,
        about,
    }]);
    let text = match grab.names.as_slice() {
        [one] => ed.level.get(one).map(say_size).unwrap_or_default(),
        _ => {
            let k = by.into_iter().find(|k| *k != 1.0).unwrap_or(1.0);
            format!("× {}", tidy(k))
        }
    };
    ed.drag_says(text, None);
}

/// A number with at most two places after the point.
fn tidy(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

/// How large a piece is, in words.
pub fn say_size(p: &Piece) -> String {
    let Some([w, h, d]) = p.size() else {
        return String::new();
    };
    match p {
        Piece::Opening(o) => format!("{} wide, {} m high", tidy(o.width), tidy(h)),
        Piece::Pillar(_) => format!("{} across, {} m high", tidy(w), tidy(h)),
        _ => format!("{} × {} m, {} m high", tidy(w), tidy(d), tidy(h)),
    }
}

/// How far and which way, in words.
fn say_way(by: Vec3) -> String {
    let part = |v: f32, plus: &str, minus: &str| {
        let v = tidy(v);
        (v != 0.0).then(|| format!("{} m {}", v.abs(), if v > 0.0 { plus } else { minus }))
    };
    let parts: Vec<String> = [
        part(by.x, "east", "west"),
        part(by.z, "south", "north"),
        part(by.y, "up", "down"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if parts.is_empty() {
        "0 m".into()
    } else {
        parts.join(", ")
    }
}

/// Draws the handles, the one under the mouse or being dragged in yellow.
pub fn paint(
    painter: &Painter,
    ed: &Editor,
    lens: &Lens,
    held: Option<&Grab>,
    mouse: Option<Pos2>,
) {
    let hot = match held {
        Some(grab) => Some(grab.handle),
        None if ed.drag.is_some() => return,
        None => mouse.and_then(|p| hit(ed, lens, p)),
    };
    let dark = Color32::from_black_alpha(150);
    // The points of a curve are not the corners of a solid.
    if let Some((piece, points)) = ed.shape()
        && !matches!(piece, Piece::Curve(_))
        && let Some(hull) = blockout_core::hull::Hull::new(&points)
    {
        for [a, b] in hull.edges {
            if let (Some(a), Some(b)) = (lens.to_screen(a), lens.to_screen(b)) {
                painter.line_segment([a, b], Stroke::new(1.5, COLORS[2]));
            }
        }
    }
    for h in handles(ed, lens) {
        // Only the handle in use stays while it is dragged.
        let corner = matches!(h.handle, Handle::Corner(_));
        if held.is_some() && !corner && hot != Some(h.handle) && hot != Some(Handle::Middle) {
            continue;
        }
        let on = hot == Some(h.handle);
        let color = match h.handle {
            _ if on => HOT,
            Handle::Axis(i) => COLORS[i],
            Handle::Ring => COLORS[1],
            Handle::Corner(i) if ed.corners.contains(&i) => HOT,
            Handle::Side(_) => Color32::from_rgb(120, 190, 255),
            Handle::Middle | Handle::Corner(_) => Color32::WHITE,
        };
        let line = Stroke::new(if on { 4.0 } else { 3.0 }, color);
        let edge = Stroke::new(line.width + 2.5, dark);
        match h.handle {
            Handle::Middle => {
                let r =
                    Rect::from_center_size(h.line[0], Vec2::splat(if on { 14.0 } else { 12.0 }));
                let stroke = Stroke::new(1.5, dark);
                painter.rect(r, 2.0, color, stroke, egui::StrokeKind::Outside);
            }
            Handle::Corner(_) => {
                let r = Rect::from_center_size(h.line[0], Vec2::splat(if on { 11.0 } else { 8.0 }));
                let stroke = Stroke::new(1.5, dark);
                painter.rect(r, 1.0, color, stroke, egui::StrokeKind::Outside);
            }
            Handle::Side(_) => {
                let r = if on { 6.5 } else { 5.0 };
                painter.circle(h.line[0], r, color, Stroke::new(1.5, dark));
            }
            Handle::Axis(_) => {
                let (a, b) = (h.line[0], h.line[1]);
                let way = (b - a).normalized();
                painter.line_segment([a, b], edge);
                painter.line_segment([a, b], line);
                if ed.tool == Tool::Scale {
                    let r = Rect::from_center_size(b, Vec2::splat(12.0));
                    let stroke = Stroke::new(1.5, dark);
                    painter.rect(r, 1.0, color, stroke, egui::StrokeKind::Outside);
                } else {
                    let side = way.rot90() * 7.0;
                    let tip = vec![b + way * 14.0, b + side, b - side];
                    painter.add(Shape::convex_polygon(tip, color, Stroke::new(1.0, dark)));
                }
            }
            Handle::Ring => {
                painter.add(Shape::line(h.line.clone(), edge));
                painter.add(Shape::line(h.line, line));
                if let (Some(grab), Some(p)) = (held, mouse)
                    && let Some(c) = lens.to_screen(grab.pivot)
                {
                    let thin = Stroke::new(1.5, HOT);
                    painter.line_segment([c, grab.from], Stroke::new(1.5, Color32::WHITE));
                    painter.line_segment([c, p], thin);
                }
            }
        }
    }
    if let Some(p) = ed.snapped_to.and_then(|c| lens.to_screen(c)) {
        painter.circle_stroke(p, 9.0, Stroke::new(4.0, dark));
        painter.circle_stroke(p, 9.0, Stroke::new(2.0, HOT));
    }
}

/// Says beside the mouse what the drag has done so far.
pub fn paint_words(painter: &Painter, ed: &Editor, mouse: Option<Pos2>, look: &Look) {
    let (Some(drag), Some(p)) = (&ed.drag, mouse) else {
        return;
    };
    if drag.says.is_empty() {
        return;
    }
    let font = egui::FontId::proportional(14.0);
    let text = painter.layout_no_wrap(drag.says.clone(), font, look.text);
    let mut r =
        Rect::from_min_size(p + Vec2::new(18.0, 18.0), text.size()).expand2(Vec2::new(7.0, 4.0));
    // Inside the view, also at its edges.
    let room = painter.clip_rect();
    r = r.translate(Vec2::new(
        (room.right() - r.right() - 4.0).min(0.0),
        (room.bottom() - r.bottom() - 4.0).min(0.0),
    ));
    painter.rect(
        r,
        4.0,
        look.label,
        Stroke::new(1.0, look.select),
        egui::StrokeKind::Outside,
    );
    painter.galley(r.min + Vec2::new(7.0, 4.0), text, look.text);
}

/// The pieces that a rectangle on the screen touches. A room must lie in it
/// as a whole: else every box drawn inside a room would take the room.
pub fn in_box(ed: &Editor, lens: &Lens, r: Rect) -> Vec<String> {
    let taken = |p: &&Piece| {
        if p.role().is_some_and(|role| !ed.shows(role)) {
            return false;
        }
        if matches!(lens, Lens::Top { .. }) {
            let hidden =
                piece_bounds(&ed.level, p).is_some_and(|b| ed.cut.is_some_and(|c| b.min.y >= c));
            if hidden || !ed.on_floor(p) {
                return false;
            }
        }
        let Some(b) = piece_bounds(&ed.level, p) else {
            return false;
        };
        let at: Vec<Option<Pos2>> = (0..8)
            .map(|i| {
                let pick = |bit: usize, a: f32, b: f32| if i & bit == 0 { a } else { b };
                lens.to_screen(Vec3::new(
                    pick(1, b.min.x, b.max.x),
                    pick(2, b.min.y, b.max.y),
                    pick(4, b.min.z, b.max.z),
                ))
            })
            .collect();
        let inside = |p: &Option<Pos2>| p.is_some_and(|p| r.contains(p));
        if matches!(p, Piece::Room(_)) {
            return at.iter().all(inside);
        }
        // Any corner in it, or any edge through it.
        at.iter().any(inside)
            || (0..8usize).any(|i| {
                [1, 2, 4].iter().any(|bit| {
                    i & bit == 0
                        && matches!((at[i], at[i | bit]), (Some(a), Some(b)) if crosses(r, a, b))
                })
            })
    };
    let names = ed.level.pieces.iter().filter(taken);
    names.map(|p| p.name().to_string()).collect()
}

/// Whether the line from `a` to `b` goes through `r`.
fn crosses(r: Rect, a: Pos2, b: Pos2) -> bool {
    let d = b - a;
    let (mut from, mut to) = (0.0f32, 1.0f32);
    for (p, d, lo, hi) in [
        (a.x, d.x, r.left(), r.right()),
        (a.y, d.y, r.top(), r.bottom()),
    ] {
        if d.abs() < 1e-6 {
            if p < lo || p > hi {
                return false;
            }
            continue;
        }
        let (t0, t1) = ((lo - p) / d, (hi - p) / d);
        from = from.max(t0.min(t1));
        to = to.min(t0.max(t1));
    }
    from <= to
}

/// Draws the box that is being dragged out.
pub fn paint_box(painter: &Painter, from: Pos2, to: Pos2, look: &Look) {
    painter.rect(
        Rect::from_two_pos(from, to),
        0.0,
        look.select.gamma_multiply(0.12),
        Stroke::new(1.0, look.select),
        egui::StrokeKind::Inside,
    );
}

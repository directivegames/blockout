//! The top-down plan image, drawn on the CPU: no graphics card needed, so it
//! works on build servers and for agents anywhere. North is up.
//!
//! Shapes are filled in their role's colour, lower ones first, so upper
//! floors cover lower ones; every piece can carry its name; the check
//! results (reach, route, problems) and the difference between two
//! versions of a level can be drawn on top.

use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use anyhow::{Result, anyhow};
use glam::{Vec2, Vec3};
use tiny_skia::{
    Color, FillRule, Paint, PathBuilder, Pixmap, PremultipliedColorU8, Rect, Stroke, Transform,
};

use crate::check::{Report, Severity};
use crate::floor::Floors;
use crate::geom::{Aabb, Shape, build, piece_bounds, ride};
use crate::level::{Dir, Level, MarkerType, Piece, Role};

/// What to draw.
#[derive(Debug, Clone)]
pub struct PlanOptions<'a> {
    /// Image size in pixels. 0 picks a size from the level's shape.
    pub width: u32,
    pub height: u32,
    /// Draw only shapes whose bottom is below this height (a floor plan of
    /// one storey: pass the storey's floor height plus about 1.5 m).
    pub cut: Option<f32>,
    /// Draw only this floor, by name, with the outlines of the one below.
    pub floor: Option<&'a str>,
    /// Write piece names.
    pub labels: bool,
    /// Draw blockers.
    pub blockers: bool,
    /// Check results to draw: reach, the route, numbered problems.
    pub report: Option<&'a Report>,
    /// Pieces to outline in blue.
    pub highlight: &'a [String],
    /// Paths the player took (play runs), drawn in magenta.
    pub trails: &'a [Vec<[f32; 3]>],
}

impl Default for PlanOptions<'_> {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            cut: None,
            floor: None,
            labels: true,
            blockers: true,
            report: None,
            highlight: &[],
            trails: &[],
        }
    }
}

/// With more pieces than this, only rooms and markers get their names.
const MOST_NAMED: usize = 300;

/// How the level maps onto the image.
#[derive(Debug, Clone, Copy)]
pub struct Frame {
    /// World x and z at the image's top-left corner.
    pub origin: Vec2,
    /// Pixels per metre.
    pub scale: f32,
    pub width: u32,
    pub height: u32,
}

impl Frame {
    /// Fits `bounds` into an image, with a margin. A size of 0 picks one
    /// from the shape of the bounds, at most 1400 pixels across.
    pub fn fit(bounds: Aabb, width: u32, height: u32) -> Self {
        let margin = 48.0;
        let size = Vec2::new(bounds.size().x, bounds.size().z).max(Vec2::splat(4.0));
        let (w, h) = if width == 0 || height == 0 {
            let longest = 1400.0f32;
            let s = (longest - 2.0 * margin) / size.max_element();
            (
                (size.x * s + 2.0 * margin).round().max(400.0) as u32,
                (size.y * s + 2.0 * margin + 40.0).round().max(300.0) as u32,
            )
        } else {
            (width, height)
        };
        let usable = Vec2::new(w as f32 - 2.0 * margin, h as f32 - 2.0 * margin - 40.0);
        let scale = (usable.x / size.x).min(usable.y / size.y).max(1.0);
        let center = Vec2::new(bounds.center().x, bounds.center().z);
        let origin = center - Vec2::new(w as f32 / 2.0, (h as f32 - 40.0) / 2.0 + 0.0) / scale;
        Self {
            origin,
            scale,
            width: w,
            height: h,
        }
    }

    /// World (x, z) to image pixels.
    pub fn px(&self, x: f32, z: f32) -> (f32, f32) {
        (
            (x - self.origin.x) * self.scale,
            (z - self.origin.y) * self.scale,
        )
    }
}

fn level_bounds(level: &Level) -> Aabb {
    let built = build(level);
    let mut b = built
        .bounds
        .unwrap_or(Aabb::new(Vec3::splat(-10.0), Vec3::splat(10.0)));
    for p in &level.pieces {
        if let Some(pb) = piece_bounds(level, p) {
            b = b.union(&pb);
        }
    }
    b
}

/// Draws the plan and returns it as a PNG file's bytes.
pub fn plan_png(level: &Level, opts: &PlanOptions) -> Result<Vec<u8>> {
    let (pixmap, _) = plan_pixmap(level, opts, None)?;
    pixmap.encode_png().map_err(|e| anyhow!("PNG: {e}"))
}

/// Draws the plan as RGBA pixels (not premultiplied), with its frame.
pub fn plan_rgba(level: &Level, opts: &PlanOptions) -> Result<(u32, u32, Vec<u8>)> {
    let (pixmap, _) = plan_pixmap(level, opts, None)?;
    Ok((pixmap.width(), pixmap.height(), unpremultiply(&pixmap)))
}

fn unpremultiply(p: &Pixmap) -> Vec<u8> {
    let mut out = Vec::with_capacity(p.data().len());
    for px in p.pixels() {
        let c = px.demultiply();
        out.extend([c.red(), c.green(), c.blue(), c.alpha()]);
    }
    out
}

/// The changes between two versions of a level, by piece name.
#[derive(Debug, Clone, Default)]
pub struct Diff {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
}

pub fn diff(old: &Level, new: &Level) -> Diff {
    let mut d = Diff::default();
    for p in &new.pieces {
        match old.get(p.name()) {
            None => d.added.push(p.name().into()),
            Some(o) if o != p => d.changed.push(p.name().into()),
            _ => {}
        }
    }
    for p in &old.pieces {
        if new.get(p.name()).is_none() {
            d.removed.push(p.name().into());
        }
    }
    d
}

/// Draws `new` with what changed since `old` outlined: added in green,
/// removed in red (where they were), changed in amber.
pub fn diff_png(old: &Level, new: &Level, opts: &PlanOptions) -> Result<Vec<u8>> {
    let (pixmap, _) = plan_pixmap(new, opts, Some(old))?;
    pixmap.encode_png().map_err(|e| anyhow!("PNG: {e}"))
}

fn plan_pixmap(level: &Level, opts: &PlanOptions, old: Option<&Level>) -> Result<(Pixmap, Frame)> {
    let floors = Floors::of(level);
    let floor = match opts.floor {
        Some(name) => Some(floors.find(name).ok_or_else(|| {
            let names: Vec<&str> = floors.list().iter().map(|f| f.name.as_str()).collect();
            anyhow!(
                "no floor is named {name:?}: the level has {}",
                names.join(", ")
            )
        })?),
        None => None,
    };
    let height_shown = |y: f32| floor.is_none_or(|f| floors.at(y) == f);
    let piece_shown = |p: &Piece| floor.is_none_or(|f| floors.of_piece(level, p) == f);
    // A line between floors shows on both.
    let line_shown = |a: [f32; 3], b: [f32; 3]| height_shown(a[1]) || height_shown(b[1]);
    let mut bounds = level_bounds(level);
    if let Some(old) = old {
        bounds = bounds.union(&level_bounds(old));
    }
    let frame = Frame::fit(bounds, opts.width, opts.height);
    let mut pm = Pixmap::new(frame.width, frame.height).ok_or_else(|| anyhow!("bad size"))?;
    let mut d = Draw {
        pm: &mut pm,
        f: frame,
        font: FontRef::try_from_slice(epaint_default_fonts::UBUNTU_LIGHT)
            .map_err(|e| anyhow!("font: {e}"))?,
    };
    d.pm.fill(Color::from_rgba8(238, 240, 243, 255));
    d.grid(bounds);

    let built = build(level);
    let mut solids: Vec<_> = built
        .solids
        .iter()
        .filter(|s| opts.cut.is_none_or(|c| s.shape.bounds().min.y < c))
        .filter(|s| opts.blockers || s.role != Role::Blocker)
        // Beams of light would cover what is under them.
        .filter(|s| !built.light.contains(&s.piece) || s.role == Role::Water)
        .filter(|s| floor.is_none_or(|f| floors.of_solid(level, s) == Some(f)))
        .collect();
    solids.sort_by(|a, b| a.shape.bounds().max.y.total_cmp(&b.shape.bounds().max.y));
    let (ylo, yhi) = solids.iter().fold((f32::MAX, f32::MIN), |(lo, hi), s| {
        let b = s.shape.bounds();
        (lo.min(b.max.y), hi.max(b.max.y))
    });
    if let Some(below) = floor.and_then(|f| f.checked_sub(1)) {
        for p in &level.pieces {
            if floors.of_piece(level, p) == below
                && matches!(
                    p,
                    Piece::Room(_) | Piece::Block(_) | Piece::Stairs(_) | Piece::Ramp(_)
                )
                && let Some(b) = piece_bounds(level, p)
            {
                let (x0, y0) = frame.px(b.min.x, b.min.z);
                let (x1, y1) = frame.px(b.max.x, b.max.z);
                d.rect_stroke_px(x0, y0, x1, y1, [0.45, 0.5, 0.56, 0.6], 1.25);
            }
        }
    }
    let faded = old.is_some();
    for s in &solids {
        let b = s.shape.bounds();
        let t = if yhi > ylo {
            (b.max.y - ylo) / (yhi - ylo)
        } else {
            1.0
        };
        let base = s.role.color();
        // Lower shapes darker, so heights read at a glance.
        let k = 0.72 + 0.28 * t;
        let mut c = base.map(|v| v * k);
        if faded {
            c = c.map(|v| v * 0.5 + 0.5);
        }
        let alpha = if s.role.see_through() { 0.35 } else { 1.0 };
        let outline = base.map(|v| v * 0.45);
        d.shape(&s.shape, c, alpha, outline);
    }

    // Reach: places to stand, green when the player gets there, red when not.
    if let Some(r) = opts.report {
        let half = r.cell / 2.0;
        for (p, ok) in &r.cells {
            if opts.cut.is_some_and(|c| p[1] >= c) || !height_shown(p[1]) {
                continue;
            }
            let col = if *ok {
                [0.15, 0.75, 0.35, 0.10]
            } else {
                [0.9, 0.15, 0.15, 0.35]
            };
            d.rect_world(p[0] - half, p[2] - half, p[0] + half, p[2] + half, col);
        }
    }

    // Jump pads, teleporters and lifts, with the way they go.
    for p in level.pieces.iter().filter(|p| piece_shown(p)) {
        let Some(r) = ride(level, p) else { continue };
        let [cr, cg, cb] = r.color;
        let b = &r.from;
        d.rect_world(b.min.x, b.min.z, b.max.x, b.max.z, [cr, cg, cb, 0.75]);
        let way: Vec<(f32, f32)> = r.way.iter().map(|p| frame.px(p.x, p.z)).collect();
        d.polyline(&way, [cr * 0.7, cg * 0.7, cb * 0.7, 0.9], 2.5);
        if let Some(&(x, y)) = way.last() {
            d.circle(x, y, 4.0, [cr * 0.7, cg * 0.7, cb * 0.7, 1.0]);
        }
    }

    // Openings: a light bar across the gap.
    for p in &level.pieces {
        if let Piece::Opening(o) = p
            && piece_shown(p)
            && let Some(b) = piece_bounds(level, p)
        {
            let window = o.sill > level.player.step;
            let col = if window {
                [0.45, 0.70, 0.95, 0.9]
            } else {
                [0.98, 0.98, 0.98, 0.9]
            };
            let (x0, z0, x1, z1) = if o.side.along_z() {
                let zc = b.center().z;
                (b.min.x, zc - 0.06, b.max.x, zc + 0.06)
            } else {
                let xc = b.center().x;
                (xc - 0.06, b.min.z, xc + 0.06, b.max.z)
            };
            d.rect_world(x0, z0, x1, z1, col);
        }
    }

    if let Some(r) = opts.report
        && let Some(route) = &r.route
    {
        for part in shown_parts(&route.points, line_shown) {
            let pts: Vec<(f32, f32)> = part.iter().map(|p| frame.px(p[0], p[2])).collect();
            d.polyline(&pts, [0.0, 0.55, 0.85, 0.95], 3.5);
        }
    }

    for trail in opts.trails {
        for part in shown_parts(trail, line_shown) {
            let pts: Vec<(f32, f32)> = part.iter().map(|p| frame.px(p[0], p[2])).collect();
            d.polyline(&pts, [0.85, 0.1, 0.75, 0.9], 2.5);
        }
        if let Some(end) = trail.last()
            && height_shown(end[1])
        {
            let (x, y) = frame.px(end[0], end[2]);
            d.circle(x, y, 5.0, [0.85, 0.1, 0.75, 1.0]);
        }
    }

    // Markers and notes.
    for p in level.pieces.iter().filter(|p| piece_shown(p)) {
        match p {
            Piece::Marker(m) => {
                let r = level.player.radius.max(0.3);
                let c = m.marker.color();
                let (cx, cy) = frame.px(m.x, m.z);
                let rp = (r * frame.scale).max(6.0);
                d.circle(cx, cy, rp, [c[0], c[1], c[2], 1.0]);
                d.circle_stroke(cx, cy, rp, [0.1, 0.1, 0.1, 0.9], 1.5);
                let a = m.facing.to_radians();
                let dir = Vec2::new(a.sin(), -a.cos());
                let tip = (cx + dir.x * rp * 1.8, cy + dir.y * rp * 1.8);
                d.polyline(&[(cx, cy), tip], [0.1, 0.1, 0.1, 0.9], 2.0);
                if m.marker == MarkerType::Camera {
                    d.circle(cx, cy, rp * 0.4, [0.1, 0.1, 0.1, 1.0]);
                }
            }
            Piece::Lamp(l) => {
                let (cx, cy) = frame.px(l.x, l.z);
                let [r, g, b] = l.color;
                d.circle(cx, cy, 3.5, [r, g, b, 1.0]);
                d.circle_stroke(cx, cy, 3.5, [0.1, 0.1, 0.1, 0.9], 1.0);
            }
            Piece::Note(n) => {
                let (cx, cy) = frame.px(n.x, n.z);
                let s = 7.0;
                d.rect_px(cx - s, cy - s, cx + s, cy + s, [1.0, 0.86, 0.2, 1.0]);
                d.rect_stroke_px(cx - s, cy - s, cx + s, cy + s, [0.35, 0.25, 0.0, 1.0], 1.2);
            }
            _ => {}
        }
    }

    // Highlights and differences.
    let outline = |d: &mut Draw, lvl: &Level, name: &str, col: [f32; 4], width: f32| {
        if let Some(p) = lvl.get(name)
            && let Some(b) = piece_bounds(lvl, p)
        {
            let (x0, y0) = frame.px(b.min.x, b.min.z);
            let (x1, y1) = frame.px(b.max.x, b.max.z);
            d.rect_stroke_px(x0 - 2.0, y0 - 2.0, x1 + 2.0, y1 + 2.0, col, width);
        }
    };
    for name in opts.highlight {
        outline(&mut d, level, name, [0.1, 0.45, 1.0, 1.0], 3.0);
    }
    let mut legend: Vec<(String, [f32; 4])> = Vec::new();
    if let Some(old) = old {
        let df = diff(old, level);
        for n in &df.removed {
            outline(&mut d, old, n, [0.9, 0.1, 0.1, 1.0], 3.0);
        }
        for n in &df.added {
            outline(&mut d, level, n, [0.1, 0.7, 0.2, 1.0], 3.0);
        }
        for n in &df.changed {
            outline(&mut d, level, n, [0.95, 0.6, 0.0, 1.0], 3.0);
        }
        legend.push((format!("added {}", df.added.len()), [0.1, 0.7, 0.2, 1.0]));
        legend.push((
            format!("removed {}", df.removed.len()),
            [0.9, 0.1, 0.1, 1.0],
        ));
        legend.push((
            format!("changed {}", df.changed.len()),
            [0.95, 0.6, 0.0, 1.0],
        ));
    }

    // Names.
    if opts.labels {
        for p in level.pieces.iter().filter(|p| piece_shown(p)) {
            let Some(b) = piece_bounds(level, p) else {
                continue;
            };
            if opts.cut.is_some_and(|c| b.min.y >= c) {
                continue;
            }
            let (cx, cy) = frame.px(b.center().x, b.center().z);
            match p {
                Piece::Room(r) => {
                    let (_, top) = frame.px(0.0, r.z - r.d / 2.0);
                    let y = (top + 18.0).min(cy);
                    let extra = if r.y != 0.0 {
                        format!("{}x{} m, floor {}", r.w, r.d, r.y)
                    } else {
                        format!("{}x{} m", r.w, r.d)
                    };
                    d.label(cx, y, &r.name, 15.0, true);
                    d.label(cx, y + 16.0, &extra, 12.0, false);
                }
                Piece::Opening(_) => {}
                // The names of very many pieces would hide the level.
                p if !matches!(p, Piece::Marker(_)) && level.pieces.len() > MOST_NAMED => {}
                Piece::Marker(m) => {
                    let rp = (level.player.radius.max(0.3) * frame.scale).max(6.0);
                    d.label(cx, cy + rp + 10.0, &m.name, 12.0, true);
                }
                Piece::Note(n) => {
                    let mut text: String = n.text.chars().take(40).collect();
                    if n.text.chars().count() > 40 {
                        text.push('…');
                    }
                    d.label(cx, cy + 16.0, &text, 12.0, false);
                }
                _ => {
                    let extra = match p {
                        Piece::Ramp(r) => format!(" ({} m up {})", r.h, arrow(r.up)),
                        Piece::Stairs(r) => format!(" ({} m up {})", r.h, arrow(r.up)),
                        // Its way ends on another floor: say on which.
                        p => match ride(level, p).map(|r| floors.at(r.to.y)) {
                            Some(to) if to != floors.of_piece(level, p) => {
                                format!(" (to {})", floors.list()[to].name)
                            }
                            _ => String::new(),
                        },
                    };
                    d.label(cx, cy, &format!("{}{extra}", p.name()), 11.0, false);
                }
            }
        }
        // Where the player comes from other floors.
        for p in level.pieces.iter().filter(|p| !piece_shown(p)) {
            if let Some(r) = ride(level, p).filter(|r| height_shown(r.to.y)) {
                let [cr, cg, cb] = r.color.map(|c| c * 0.7);
                let (x, y) = frame.px(r.to.x, r.to.z);
                d.circle(x, y, 4.0, [cr, cg, cb, 1.0]);
                let from = &floors.list()[floors.of_piece(level, p)].name;
                let text = format!("from {} ({from})", p.name());
                d.label(x, y + 12.0, &text, 11.0, false);
            }
        }
    }

    // Numbered problems.
    if let Some(r) = opts.report {
        for (i, p) in r.problems.iter().enumerate() {
            let Some(at) = p.at.filter(|at| height_shown(at[1])) else {
                continue;
            };
            let (cx, cy) = frame.px(at[0], at[2]);
            let col = match p.severity {
                Severity::Error => [0.85, 0.1, 0.1, 1.0],
                Severity::Warning => [0.95, 0.55, 0.0, 1.0],
                Severity::Info => [0.3, 0.45, 0.8, 1.0],
            };
            d.circle(cx, cy, 10.0, col);
            d.text_centered(cx, cy, &(i + 1).to_string(), 13.0, [1.0, 1.0, 1.0, 1.0]);
        }
    }

    // Title, scale bar, north arrow.
    let title = if level.name.is_empty() {
        "Untitled level".to_string()
    } else {
        level.name.clone()
    };
    let mut sub = String::new();
    if let Some(f) = floor {
        let f = &floors.list()[f];
        sub += &format!("  floor {} at {} m", f.name, f.y);
    }
    if let Some(c) = opts.cut {
        sub += &format!("  shapes below {c} m");
    }
    if let Some(r) = opts.report {
        sub += &format!(
            "  {} errors, {} warnings, {:.0}% reachable",
            r.errors(),
            r.warnings(),
            r.stats.reachable * 100.0
        );
        if let Some(route) = &r.route {
            sub += &format!(
                ", route {:.0} m / {:.0} s / {} jumps",
                route.length, route.seconds, route.jumps
            );
        }
    }
    d.text(12.0, 22.0, &title, 18.0, [0.1, 0.1, 0.12, 1.0]);
    if !sub.is_empty() {
        d.text(12.0, 40.0, sub.trim(), 13.0, [0.25, 0.25, 0.3, 1.0]);
    }
    d.scale_bar();
    d.north();
    let mut lx = 12.0;
    let ly = frame.height as f32 - 34.0;
    for (text, col) in legend {
        d.rect_px(lx, ly - 10.0, lx + 12.0, ly + 2.0, col);
        d.text(lx + 16.0, ly, &text, 13.0, [0.1, 0.1, 0.1, 1.0]);
        lx += 120.0;
    }
    Ok((pm, frame))
}

/// The runs of `points` whose every step `shown` lets through.
pub fn shown_parts(
    points: &[[f32; 3]],
    shown: impl Fn([f32; 3], [f32; 3]) -> bool,
) -> Vec<&[[f32; 3]]> {
    let mut parts = Vec::new();
    let mut from = 0;
    for i in 1..=points.len() {
        let goes_on = i < points.len() && shown(points[i - 1], points[i]);
        if !goes_on {
            if i - from > 1 {
                parts.push(&points[from..i]);
            }
            from = i;
        }
    }
    parts
}

fn arrow(d: Dir) -> &'static str {
    match d {
        Dir::North => "north",
        Dir::South => "south",
        Dir::East => "east",
        Dir::West => "west",
    }
}

struct Draw<'a> {
    pm: &'a mut Pixmap,
    f: Frame,
    font: FontRef<'static>,
}

fn paint(c: [f32; 4]) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(
        Color::from_rgba(
            c[0].clamp(0.0, 1.0),
            c[1].clamp(0.0, 1.0),
            c[2].clamp(0.0, 1.0),
            c[3].clamp(0.0, 1.0),
        )
        .unwrap_or(Color::BLACK),
    );
    p.anti_alias = true;
    p
}

impl Draw<'_> {
    fn grid(&mut self, bounds: Aabb) {
        let f = self.f;
        let (wx0, wz0) = (f.origin.x, f.origin.y);
        let (wx1, wz1) = (
            wx0 + f.width as f32 / f.scale,
            wz0 + f.height as f32 / f.scale,
        );
        let _ = bounds;
        let fine = f.scale >= 12.0;
        let step = if fine { 1.0 } else { 5.0 };
        let mut x = (wx0 / step).floor() * step;
        while x <= wx1 {
            let major = (x / 5.0).round() * 5.0 == x;
            let a = if major { 0.12 } else { 0.06 };
            let (px, _) = f.px(x, 0.0);
            self.rect_px(px - 0.5, 0.0, px + 0.5, f.height as f32, [0.0, 0.0, 0.1, a]);
            x += step;
        }
        let mut z = (wz0 / step).floor() * step;
        while z <= wz1 {
            let major = (z / 5.0).round() * 5.0 == z;
            let a = if major { 0.12 } else { 0.06 };
            let (_, py) = f.px(0.0, z);
            self.rect_px(0.0, py - 0.5, f.width as f32, py + 0.5, [0.0, 0.0, 0.1, a]);
            z += step;
        }
    }

    fn shape(&mut self, s: &Shape, fill: [f32; 3], alpha: f32, line: [f32; 3]) {
        let f = self.f;
        match *s {
            Shape::Box(b) | Shape::Wedge { b, .. } => {
                let (x0, y0) = f.px(b.min.x, b.min.z);
                let (x1, y1) = f.px(b.max.x, b.max.z);
                self.rect_px(x0, y0, x1, y1, [fill[0], fill[1], fill[2], alpha]);
                self.rect_stroke_px(x0, y0, x1, y1, [line[0], line[1], line[2], 0.9], 1.0);
                if let Shape::Wedge { up, .. } = *s {
                    // Chevrons pointing up the slope.
                    let (dx, dz) = up.vector();
                    let c = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
                    let len = ((x1 - x0).abs().min((y1 - y0).abs()) * 0.3).max(4.0);
                    let d = (dx * len, dz * len);
                    let side = (-d.1 * 0.6, d.0 * 0.6);
                    for k in [-0.6f32, 0.2] {
                        let base = (c.0 + d.0 * k, c.1 + d.1 * k);
                        let tip = (base.0 + d.0 * 0.6, base.1 + d.1 * 0.6);
                        self.polyline(
                            &[
                                (base.0 + side.0, base.1 + side.1),
                                tip,
                                (base.0 - side.0, base.1 - side.1),
                            ],
                            [line[0], line[1], line[2], 0.9],
                            1.5,
                        );
                    }
                }
            }
            Shape::Cylinder { base, radius, .. } => {
                let (cx, cy) = f.px(base.x, base.z);
                let r = radius * f.scale;
                self.circle(cx, cy, r, [fill[0], fill[1], fill[2], alpha]);
                self.circle_stroke(cx, cy, r, [line[0], line[1], line[2], 0.9], 1.0);
            }
            Shape::Hull(ref h) => {
                let pts: Vec<(f32, f32)> = h.outline.iter().map(|p| f.px(p.x, p.y)).collect();
                self.polygon(&pts, [fill[0], fill[1], fill[2], alpha]);
                for [a, b] in &h.edges {
                    let (a, b) = (f.px(a.x, a.z), f.px(b.x, b.z));
                    self.polyline(&[a, b], [line[0], line[1], line[2], 0.6], 1.0);
                }
            }
        }
    }

    fn polygon(&mut self, pts: &[(f32, f32)], c: [f32; 4]) {
        let Some((first, rest)) = pts.split_first() else {
            return;
        };
        let mut path = PathBuilder::new();
        path.move_to(first.0, first.1);
        for p in rest {
            path.line_to(p.0, p.1);
        }
        path.close();
        if let Some(path) = path.finish() {
            self.pm.fill_path(
                &path,
                &paint(c),
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }

    fn rect_world(&mut self, x0: f32, z0: f32, x1: f32, z1: f32, c: [f32; 4]) {
        let (a, b) = self.f.px(x0, z0);
        let (cx, d) = self.f.px(x1, z1);
        self.rect_px(a, b, cx, d, c);
    }

    fn rect_px(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: [f32; 4]) {
        if let Some(r) = Rect::from_ltrb(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)) {
            // Without anti-aliasing: tiny-skia's anti-aliased rectangle
            // asserts on rectangles under a pixel wide (grid lines).
            let mut p = paint(c);
            p.anti_alias = false;
            self.pm.fill_rect(r, &p, Transform::identity(), None);
        }
    }

    fn rect_stroke_px(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: [f32; 4], w: f32) {
        if let Some(r) = Rect::from_ltrb(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)) {
            let path = PathBuilder::from_rect(r);
            self.pm.stroke_path(
                &path,
                &paint(c),
                &Stroke {
                    width: w.max(1.25),
                    ..Stroke::default()
                },
                Transform::identity(),
                None,
            );
        }
    }

    fn circle(&mut self, x: f32, y: f32, r: f32, c: [f32; 4]) {
        if let Some(path) = PathBuilder::from_circle(x, y, r.max(0.5)) {
            self.pm.fill_path(
                &path,
                &paint(c),
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }

    fn circle_stroke(&mut self, x: f32, y: f32, r: f32, c: [f32; 4], w: f32) {
        if let Some(path) = PathBuilder::from_circle(x, y, r.max(0.5)) {
            self.pm.stroke_path(
                &path,
                &paint(c),
                &Stroke {
                    width: w.max(1.25),
                    ..Stroke::default()
                },
                Transform::identity(),
                None,
            );
        }
    }

    fn polyline(&mut self, pts: &[(f32, f32)], c: [f32; 4], w: f32) {
        if pts.len() < 2 {
            return;
        }
        let mut pb = PathBuilder::new();
        pb.move_to(pts[0].0, pts[0].1);
        for p in &pts[1..] {
            pb.line_to(p.0, p.1);
        }
        if let Some(path) = pb.finish() {
            self.pm.stroke_path(
                &path,
                &paint(c),
                &Stroke {
                    width: w.max(1.25),
                    line_cap: tiny_skia::LineCap::Round,
                    line_join: tiny_skia::LineJoin::Round,
                    ..Stroke::default()
                },
                Transform::identity(),
                None,
            );
        }
    }

    fn scale_bar(&mut self) {
        let f = self.f;
        // A round length about 120 pixels long.
        let target = 120.0 / f.scale;
        let len = [0.5f32, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0]
            .into_iter()
            .min_by(|a, b| (a - target).abs().total_cmp(&(b - target).abs()))
            .unwrap();
        let px = len * f.scale;
        let x0 = f.width as f32 - px - 20.0;
        let y = f.height as f32 - 16.0;
        self.rect_px(x0, y - 4.0, x0 + px, y, [0.1, 0.1, 0.12, 1.0]);
        self.rect_px(x0, y - 10.0, x0 + 2.0, y, [0.1, 0.1, 0.12, 1.0]);
        self.rect_px(x0 + px - 2.0, y - 10.0, x0 + px, y, [0.1, 0.1, 0.12, 1.0]);
        let label = if len < 1.0 {
            format!("{len} m")
        } else {
            format!("{} m", len as u32)
        };
        self.text_centered(x0 + px / 2.0, y - 14.0, &label, 13.0, [0.1, 0.1, 0.12, 1.0]);
    }

    fn north(&mut self) {
        let x = self.f.width as f32 - 26.0;
        let y = 30.0;
        let mut pb = PathBuilder::new();
        pb.move_to(x, y - 14.0);
        pb.line_to(x + 8.0, y + 8.0);
        pb.line_to(x, y + 3.0);
        pb.line_to(x - 8.0, y + 8.0);
        pb.close();
        if let Some(path) = pb.finish() {
            self.pm.fill_path(
                &path,
                &paint([0.1, 0.1, 0.12, 1.0]),
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        self.text_centered(x, y + 20.0, "N", 13.0, [0.1, 0.1, 0.12, 1.0]);
    }

    fn text_width(&self, text: &str, size: f32) -> f32 {
        let sf = self.font.as_scaled(PxScale::from(size));
        let mut w = 0.0;
        let mut prev = None;
        for ch in text.chars() {
            let id = sf.glyph_id(ch);
            if let Some(p) = prev {
                w += sf.kern(p, id);
            }
            w += sf.h_advance(id);
            prev = Some(id);
        }
        w
    }

    /// A name over a pale box, centred on (x, y).
    fn label(&mut self, x: f32, y: f32, text: &str, size: f32, bold: bool) {
        if text.is_empty() {
            return;
        }
        let w = self.text_width(text, size);
        let h = size * 1.05;
        self.rect_px(
            x - w / 2.0 - 3.0,
            y - h / 2.0 - 1.0,
            x + w / 2.0 + 3.0,
            y + h / 2.0 + 1.0,
            [1.0, 1.0, 1.0, 0.72],
        );
        let col = if bold {
            [0.05, 0.05, 0.08, 1.0]
        } else {
            [0.2, 0.2, 0.25, 1.0]
        };
        self.text_centered(x, y, text, size, col);
        if bold {
            // A second pass half a pixel over reads as bold.
            self.text(x - w / 2.0 + 0.5, y + size * 0.35, text, size, col);
        }
    }

    fn text_centered(&mut self, x: f32, y: f32, text: &str, size: f32, c: [f32; 4]) {
        let w = self.text_width(text, size);
        self.text(x - w / 2.0, y + size * 0.35, text, size, c);
    }

    /// Text with its baseline at `y`.
    fn text(&mut self, x: f32, y: f32, text: &str, size: f32, c: [f32; 4]) {
        let scale = PxScale::from(size);
        let sf = self.font.as_scaled(scale);
        let (w, h) = (self.pm.width() as i32, self.pm.height() as i32);
        let mut caret = x;
        let mut prev = None;
        for ch in text.chars() {
            let id = sf.glyph_id(ch);
            if let Some(p) = prev {
                caret += sf.kern(p, id);
            }
            let glyph = id.with_scale_and_position(scale, ab_glyph::point(caret, y));
            caret += sf.h_advance(id);
            prev = Some(id);
            let Some(outline) = self.font.outline_glyph(glyph) else {
                continue;
            };
            let bb = outline.px_bounds();
            let pixels = self.pm.pixels_mut();
            outline.draw(|gx, gy, cov| {
                let px = bb.min.x as i32 + gx as i32;
                let py = bb.min.y as i32 + gy as i32;
                if px < 0 || py < 0 || px >= w || py >= h {
                    return;
                }
                let a = (cov * c[3]).clamp(0.0, 1.0);
                let dst = &mut pixels[(py * w + px) as usize];
                let blend = |s: f32, d: u8| (s * 255.0 * a + d as f32 * (1.0 - a)).round() as u8;
                let r = blend(c[0], dst.red());
                let g = blend(c[1], dst.green());
                let b = blend(c[2], dst.blue());
                let al = (a * 255.0 + dst.alpha() as f32 * (1.0 - a)).round() as u8;
                if let Some(p) =
                    PremultipliedColorU8::from_rgba(r.min(al), g.min(al), b.min(al), al)
                {
                    *dst = p;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::{Marker, Preset, Room};

    #[test]
    fn the_plan_of_a_small_level_is_a_png() {
        let mut l = Level::new("Plan test", Preset::Fps);
        l.pieces.push(Piece::Room(Room {
            name: "hall".into(),
            ..Room::default()
        }));
        l.pieces.push(Piece::Marker(Marker {
            name: "start".into(),
            ..Marker::default()
        }));
        let report = crate::check::check(&l);
        let png = plan_png(
            &l,
            &PlanOptions {
                report: Some(&report),
                ..PlanOptions::default()
            },
        )
        .unwrap();
        assert_eq!(&png[1..4], b"PNG");
        let (w, h, px) = plan_rgba(&l, &PlanOptions::default()).unwrap();
        assert_eq!(px.len(), (w * h * 4) as usize);
        // Not all one colour.
        assert!(px.chunks(4).any(|p| p != &px[0..4]));
    }

    #[test]
    fn a_line_is_split_where_it_leaves_the_floor() {
        let on = |y: f32| [0.0, y, 0.0];
        let line = [on(0.0), on(0.0), on(4.0), on(4.0), on(0.0)];
        let ground = |a: [f32; 3], b: [f32; 3]| a[1] < 1.0 || b[1] < 1.0;
        let parts = shown_parts(&line, ground);
        assert_eq!(parts, [&line[0..3], &line[3..5]]);
        assert!(shown_parts(&[], ground).is_empty());
    }

    #[test]
    fn a_plan_of_one_floor_leaves_out_the_others() {
        let mut l = Level::new("Two floors", Preset::Fps);
        for (name, y, w) in [("down", 0.0, 12.0), ("up", 3.7, 6.0)] {
            l.pieces.push(Piece::Room(Room {
                name: name.into(),
                y,
                w,
                ..Room::default()
            }));
        }
        let plan = |floor| {
            plan_rgba(
                &l,
                &PlanOptions {
                    floor,
                    ..PlanOptions::default()
                },
            )
        };
        let (ground, upper) = (plan(Some("Ground")).unwrap(), plan(Some("Upper")).unwrap());
        assert_ne!(ground.2, upper.2);
        assert_ne!(ground.2, plan(None).unwrap().2);
        let e = plan(Some("Attic")).unwrap_err().to_string();
        assert!(e.contains("Ground, Upper"), "{e}");
    }

    #[test]
    fn a_diff_lists_added_removed_and_changed_pieces() {
        let mut a = Level::new("t", Preset::Fps);
        a.pieces.push(Piece::Room(Room {
            name: "x".into(),
            ..Room::default()
        }));
        a.pieces.push(Piece::Room(Room {
            name: "y".into(),
            x: 10.0,
            ..Room::default()
        }));
        let mut b = a.clone();
        b.pieces.remove(1);
        if let Piece::Room(r) = &mut b.pieces[0] {
            r.w = 5.0;
        }
        b.pieces.push(Piece::Room(Room {
            name: "z".into(),
            x: -10.0,
            ..Room::default()
        }));
        let d = diff(&a, &b);
        assert_eq!(d.added, vec!["z"]);
        assert_eq!(d.removed, vec!["y"]);
        assert_eq!(d.changed, vec!["x"]);
        assert!(diff_png(&a, &b, &PlanOptions::default()).is_ok());
    }

    #[test]
    fn blockers_can_be_left_out_of_the_plan() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(Piece::Room(Room {
            name: "hall".into(),
            ..Room::default()
        }));
        let without = plan_rgba(&l, &PlanOptions::default()).unwrap();
        l.pieces.push(Piece::Block(crate::level::Block {
            name: "clip".into(),
            role: Role::Blocker,
            ..Default::default()
        }));
        let bare = PlanOptions {
            labels: false,
            ..PlanOptions::default()
        };
        let hidden = PlanOptions {
            blockers: false,
            ..bare.clone()
        };
        assert_ne!(
            plan_rgba(&l, &bare).unwrap().2,
            plan_rgba(&l, &hidden).unwrap().2
        );
        l.pieces.pop();
        assert_eq!(without.0, plan_rgba(&l, &hidden).unwrap().0);
    }
}

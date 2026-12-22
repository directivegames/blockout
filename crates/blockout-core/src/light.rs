//! Light from lamps and from surfaces that give light, worked out once for a
//! whole level: how much of it each place on each surface gets, with walls in
//! the way, what the lit surfaces around it throw back, and how much of the
//! sky it sees. The renderer only looks it up.
//!
//! Light here is as bright as it looks, as in the games this is made after:
//! 1 shows a surface in its own colours, and two lamps of 0.5 make 1.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use glam::{Vec2, Vec3};

use crate::geom::{Aabb, Built, Mesh, Part, Shape, Solid};
use crate::hull::curve_sheet;
use crate::level::{Level, Piece, Role};
use crate::material::{Material, See, by_name, dress};

/// Light gets close to this near a lamp, and never past it.
pub const BRIGHTEST: f32 = 2.0;
/// Less light than this is as it is. More is eased toward [`BRIGHTEST`]: cut
/// off there, a lamp near a wall would make a flat disc with a hard edge.
const EASED: f32 = 1.2;
/// Less light than this from one lamp is left out.
const FAINT: f32 = 0.005;
/// How far apart the places are that the light is worked out for, in metres.
/// Wider in a level too large for one picture.
const APART: f32 = 0.25;
/// The most places along one side of one face.
const MOST_ALONG: usize = 512;
/// The largest width and height of the picture of the light.
const LARGEST: usize = 4096;
/// A light-giving surface counts as lamps at most this far apart, in metres.
const PATCH: f32 = 1.5;
/// With more of these lamps than this, they get further apart.
const MOST_PATCHES: usize = 6000;
/// Places are looked at this far off their surface.
const OFF: f32 = 0.03;
/// How many ways each place looks for the sky.
const LOOKS: usize = 40;
/// A lamp is a ball of this radius, so its shadows have soft edges.
const BALL: f32 = 0.2;
/// How many lines from a place to a lamp tell how much of the lamp it sees.
const LINES: usize = 24;
/// If these first few agree, the others are left out.
const FIRST: usize = 6;
/// The lines of a place start this far around it, in steps between places.
/// More than half, so that places beside each other share some.
const AROUND: f32 = 1.5;
/// A lamp that gives a place less than this gets one line.
const LITTLE: f32 = 0.01;
/// What is thinner than this both ways, such as a bar or a torch holder,
/// throws no shadow of a lamp: the places are too far apart for it.
const THIN: f32 = 0.4;
/// How far apart the places are that light thrown back is worked out for.
const BOUNCE_APART: f32 = 0.5;
/// How many ways they look for lit surfaces.
const BOUNCE_LOOKS: usize = 48;
/// How much of its light a surface throws back.
const THROWN_BACK: f32 = 0.3;
/// Nothing further away than this hides the sky, in metres.
const SKY: f32 = 300.0;

/// A lamp, or a small part of a surface that gives light.
#[derive(Debug, Clone, Copy)]
struct Source {
    at: Vec3,
    power: Vec3,
    /// Which way its surface faces. `None`: it shines all around.
    out: Option<Vec3>,
    /// Keeps the light finite close to it: its size, as a square.
    size: f32,
    /// The way a beam points, and the cosines at its edge and where it
    /// starts to fade.
    beam: Option<(Vec3, f32, f32)>,
    /// How far its light counts.
    reach: f32,
    /// Its number, to spread the lines to the parts of a surface.
    number: usize,
    /// Which of its parts are in the open, a bit for each: those of a lamp
    /// that hangs close to a wall can be inside the wall.
    open: u64,
}

impl Source {
    fn new(at: Vec3, power: Vec3, out: Option<Vec3>, size: f32) -> Self {
        Self {
            at,
            power,
            out,
            size,
            beam: None,
            reach: (power.max_element() / FAINT).sqrt(),
            number: 0,
            open: 0,
        }
    }

    /// The light on a surface at `p` that faces `n`, if nothing is in the
    /// way. Without `n`, on something round.
    fn on(&self, p: Vec3, n: Option<Vec3>) -> Vec3 {
        let to = self.at - p;
        let far = to.length_squared();
        if far > self.reach * self.reach {
            return Vec3::ZERO;
        }
        let dir = to / far.sqrt().max(1e-4);
        let mut k = n.map_or(0.5, |n| n.dot(dir));
        if let Some(out) = self.out {
            k *= -out.dot(dir);
            if out.dot(dir) >= 0.0 {
                return Vec3::ZERO;
            }
        }
        if let Some((way, edge, full)) = self.beam {
            k *= ((-way.dot(dir) - edge) / (full - edge)).clamp(0.0, 1.0);
        }
        if k <= 0.0 {
            return Vec3::ZERO;
        }
        self.power * k / (far + self.size)
    }
}

impl Source {
    /// A part of a lamp's ball. The second half of them is opposite the
    /// first.
    fn part(&self, k: usize) -> Vec3 {
        let out = ball(k % LINES) * BALL;
        self.at + if k < LINES { out } else { -out }
    }
}

/// An amount of light as it is shown. See [`EASED`].
fn eased(light: f32) -> f32 {
    if light <= EASED {
        return light;
    }
    let room = BRIGHTEST - EASED;
    let over = light - EASED;
    EASED + room * over / (over + room)
}

/// Boxes in a tree, to find the few that matter.
#[derive(Debug, Default)]
struct Tree {
    nodes: Vec<Node>,
    /// The boxes in the order the leaves have them.
    order: Vec<u32>,
}

#[derive(Debug, Clone, Copy)]
struct Node {
    min: Vec3,
    max: Vec3,
    /// A leaf's first box, or the first of a branch's two nodes.
    first: u32,
    /// How many boxes a leaf has. 0 for a branch.
    count: u32,
}

impl Node {
    /// Where a way comes into it, if it does before `far`. `by` is one
    /// divided by the way.
    fn enter(&self, from: Vec3, by: Vec3, far: f32) -> Option<f32> {
        let (a, b) = ((self.min - from) * by, (self.max - from) * by);
        let enter = a.min(b).max_element().max(0.0);
        let leave = a.max(b).min_element().min(far);
        // A flat box seen from its own plane gives no number.
        if enter.is_nan() || leave.is_nan() {
            return Some(0.0);
        }
        (enter <= leave).then_some(enter)
    }
}

impl Tree {
    fn new(boxes: &[Aabb]) -> Self {
        let mut t = Self {
            nodes: Vec::with_capacity(boxes.len()),
            order: (0..boxes.len() as u32).collect(),
        };
        if boxes.is_empty() {
            return t;
        }
        t.nodes.push(Node {
            min: Vec3::ZERO,
            max: Vec3::ZERO,
            first: 0,
            count: boxes.len() as u32,
        });
        let mut todo = vec![0];
        while let Some(i) = todo.pop() {
            let Node { first, count, .. } = t.nodes[i];
            let part = &mut t.order[first as usize..(first + count) as usize];
            let (mut min, mut max) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
            let (mut low, mut high) = (min, max);
            for &b in part.iter() {
                let b = &boxes[b as usize];
                (min, max) = (min.min(b.min), max.max(b.max));
                let c = b.center();
                (low, high) = (low.min(c), high.max(c));
            }
            (t.nodes[i].min, t.nodes[i].max) = (min, max);
            let wide = high - low;
            if count <= 4 || wide.max_element() <= 0.0 {
                continue;
            }
            let axis = wide.max_position();
            let half = count / 2;
            part.select_nth_unstable_by(half as usize, |a, b| {
                let at = |i: &u32| boxes[*i as usize].center()[axis];
                at(a).total_cmp(&at(b))
            });
            let to = t.nodes.len();
            for (first, count) in [(first, half), (first + half, count - half)] {
                t.nodes.push(Node {
                    first,
                    count,
                    ..t.nodes[i]
                });
            }
            (t.nodes[i].first, t.nodes[i].count) = (to as u32, 0);
            todo.extend([to, to + 1]);
        }
        t
    }

    /// Whether `hit` says yes to a box in a node that `touches` lets in.
    /// `hit` gets the place in `order`.
    fn any(&self, touches: impl Fn(&Node) -> bool, hit: impl Fn(usize) -> bool) -> bool {
        if self.nodes.is_empty() {
            return false;
        }
        let mut stack = [0u32; 64];
        let mut n = 1;
        while n > 0 {
            n -= 1;
            let node = &self.nodes[stack[n] as usize];
            if !touches(node) {
                continue;
            }
            if node.count == 0 {
                stack[n] = node.first;
                stack[n + 1] = node.first + 1;
                n += 2;
            } else if (node.first..node.first + node.count).any(|i| hit(i as usize)) {
                return true;
            }
        }
        false
    }

    /// The nearest of the boxes' things on a way, by where `hit` says it is,
    /// and its place in `order`. [`SKY`] and no place if there is none.
    fn first(&self, from: Vec3, way: Vec3, hit: impl Fn(usize) -> Option<f32>) -> (f32, usize) {
        let by = way.recip();
        let mut best = (SKY, usize::MAX);
        let enter = |i: u32, far: f32| self.nodes[i as usize].enter(from, by, far);
        let mut stack = [(0u32, 0.0f32); 64];
        let mut n = (!self.nodes.is_empty()) as usize;
        while n > 0 {
            n -= 1;
            let (i, at) = stack[n];
            if at > best.0 {
                continue;
            }
            let node = &self.nodes[i as usize];
            if node.count > 0 {
                for i in node.first as usize..(node.first + node.count) as usize {
                    if let Some(t) = hit(i).filter(|t| *t < best.0) {
                        best = (t, i);
                    }
                }
                continue;
            }
            let [a, b] = [node.first, node.first + 1].map(|i| (i, enter(i, best.0)));
            // The nearer one comes last, so it is looked at first.
            let (near, far) = if a.1 <= b.1 { (a, b) } else { (b, a) };
            for (i, at) in [far, near] {
                if let Some(at) = at {
                    stack[n] = (i, at);
                    n += 1;
                }
            }
        }
        best
    }
}

/// Whether a solid throws a shadow of lamps. All of them hide the sky.
fn throws_shadow(piece: &Piece, s: &Solid) -> bool {
    match piece {
        Piece::Room(_) | Piece::Brush(_) | Piece::Curve(_) | Piece::Stairs(_) => true,
        _ => {
            let mut sides = s.shape.bounds().size().to_array();
            sides.sort_by(f32::total_cmp);
            sides[1] >= THIN
        }
    }
}

/// A wall that light passes on neither side.
#[derive(Debug, Clone, Copy)]
struct Wall {
    corner: Vec3,
    sides: [Vec3; 2],
    /// See [`throws_shadow`].
    shadow: bool,
}

/// What gives light in a level, and what is in its way.
#[derive(Debug)]
pub struct Lights {
    sources: Vec<Source>,
    /// In the order of `tree`.
    walls: Vec<Wall>,
    tree: Tree,
    /// Shapes with an inside, where no light comes.
    solids: Vec<(Aabb, Shape)>,
    solid_tree: Tree,
}

/// Whether anything in the level gives light.
pub fn gives_light(level: &Level) -> bool {
    level.pieces.iter().any(|p| matches!(p, Piece::Lamp(_)))
        || level.materials.iter().any(|m| m.light > 0.0)
}

impl Lights {
    /// `color` tells the colour of the light of a material.
    pub fn new(level: &Level, built: &Built, color: impl Fn(&Material) -> [f32; 3]) -> Self {
        let mut sources = Vec::new();
        for p in &level.pieces {
            let Piece::Lamp(l) = p else { continue };
            if l.power <= 0.0 {
                continue;
            }
            let at = Vec3::new(l.x, l.y, l.z);
            let mut s = Source::new(at, Vec3::from(l.color) * l.power, None, 0.02);
            if l.beam > 0.0 {
                let half = (l.beam / 2.0).to_radians();
                s.beam = Some((l.direction(), half.cos(), (half * 0.7).cos()));
            }
            sources.push(s);
        }

        let names = by_name(level);
        let mut walls: Vec<([Vec3; 3], bool)> = Vec::new();
        let mut solids = Vec::new();
        // Surfaces that give light: a triangle, the way it faces, and what
        // each square metre gives.
        let mut shining: Vec<([Vec3; 3], Vec3)> = Vec::new();
        let gives: Vec<Vec3> = level
            .materials
            .iter()
            .map(|m| match m.light > 0.0 {
                true => Vec3::from(color(m)) * m.light,
                false => Vec3::ZERO,
            })
            .collect();
        let mut sheets = std::collections::HashSet::new();
        for s in &built.solids {
            let shadow = throws_shadow(&level.pieces[s.piece], s);
            let opaque = !(s.role.see_through()
                || s.role == Role::Blocker
                || s.part == Part::Lift
                || built.light.contains(&s.piece));
            let sheet = match &level.pieces[s.piece] {
                Piece::Curve(c) => names.get(c.material.as_str()).map(|m| (c, *m)),
                _ => None,
            };
            if let Some((c, m)) = sheet {
                if sheets.insert(s.piece) {
                    let (mesh, _) = curve_sheet(c, 1.0);
                    // The second half is the back of the first.
                    let front = &mesh.indices[..mesh.indices.len() / 2];
                    for t in front.as_chunks::<3>().0 {
                        let t = [0, 1, 2].map(|i| Vec3::from(mesh.positions[t[i] as usize]));
                        if gives[m] != Vec3::ZERO {
                            shining.push((t, gives[m]));
                        }
                        if opaque && level.materials[m].see == See::Solid {
                            walls.push((t, shadow));
                        }
                    }
                }
                continue;
            }
            let triangles = |mesh: &Mesh| -> Vec<[Vec3; 3]> {
                let at = |i: u32| Vec3::from(mesh.positions[i as usize]);
                let all = mesh.indices.as_chunks::<3>().0.iter();
                all.map(|t| [at(t[0]), at(t[1]), at(t[2])]).collect()
            };
            let sides = dress(level, &names, s);
            let mut clear = false;
            for d in &sides {
                let Some(m) = d.material else { continue };
                clear |= level.materials[m].see != See::Solid;
                if gives[m] != Vec3::ZERO {
                    shining.extend(triangles(&d.mesh).into_iter().map(|t| (t, gives[m])));
                }
            }
            if !opaque {
                continue;
            }
            if clear {
                // A grate or a flame: only its solid sides stop light.
                for d in &sides {
                    if d.material
                        .is_none_or(|m| level.materials[m].see == See::Solid)
                    {
                        walls.extend(triangles(&d.mesh).into_iter().map(|t| (t, shadow)));
                    }
                }
                continue;
            }
            let mut mesh = Mesh::default();
            s.shape.mesh(&mut mesh);
            walls.extend(triangles(&mesh).into_iter().map(|t| (t, shadow)));
            solids.push((s.shape.bounds(), s.shape.clone()));
        }

        let boxes: Vec<Aabb> = walls
            .iter()
            .map(|(t, _)| Aabb::new(t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2])))
            .collect();
        let tree = Tree::new(&boxes);
        let walls = tree
            .order
            .iter()
            .map(|&i| {
                let ([a, b, c], shadow) = walls[i as usize];
                Wall {
                    corner: a,
                    sides: [b - a, c - a],
                    shadow,
                }
            })
            .collect();
        let boxes: Vec<Aabb> = solids.iter().map(|(b, _)| *b).collect();
        let solid_tree = Tree::new(&boxes);
        let mut out = Self {
            sources,
            walls,
            tree,
            solids,
            solid_tree,
        };
        out.add_surfaces(&shining);
        for (i, s) in out.sources.iter_mut().enumerate() {
            s.number = i;
        }
        for i in 0..out.sources.len() {
            let s = out.sources[i];
            if s.out.is_none() {
                let open = |k: &usize| out.wall_between(s.at, s.part(*k), true).is_none();
                let open = (0..LINES * 2).filter(open).fold(0, |all, k| all | 1 << k);
                out.sources[i].open = open;
            }
        }
        out
    }

    /// Turns surfaces into many small lamps.
    fn add_surfaces(&mut self, shining: &[([Vec3; 3], Vec3)]) {
        let area = |t: &[Vec3; 3]| (t[1] - t[0]).cross(t[2] - t[0]).length() / 2.0;
        let all: f32 = shining.iter().map(|(t, _)| area(t)).sum();
        let apart = PATCH.max((all / MOST_PATCHES as f32 * 2.0).sqrt());
        let mut found = Vec::new();
        let mut todo: Vec<([Vec3; 3], Vec3)> = shining.to_vec();
        while let Some((t, gives)) = todo.pop() {
            let long = [0, 1, 2].map(|i| t[i].distance(t[(i + 1) % 3]));
            let i = Vec3::from(long).max_position();
            if long[i] > apart * 1.5 {
                let (a, b, c) = (t[i], t[(i + 1) % 3], t[(i + 2) % 3]);
                let mid = (a + b) / 2.0;
                todo.extend([([a, mid, c], gives), ([mid, b, c], gives)]);
                continue;
            }
            let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
            let area = area(&t);
            let at = (t[0] + t[1] + t[2]) / 3.0 + n * OFF;
            // The parts inside something shine on nothing.
            if area < 1e-5 || self.inside(at) {
                continue;
            }
            let size = area / std::f32::consts::PI;
            found.push(Source::new(at, gives * area, Some(n), size));
        }
        self.sources.extend(found);
    }

    /// How many lamps it reckons with.
    pub fn count(&self) -> usize {
        self.sources.len()
    }

    fn inside(&self, p: Vec3) -> bool {
        self.solid_tree.any(
            |n| p.cmpge(n.min).all() && p.cmple(n.max).all(),
            |i| {
                let (_, shape) = &self.solids[self.solid_tree.order[i] as usize];
                shape.contains(p)
            },
        )
    }

    /// Whether something is between two places: anything, or only what
    /// throws shadows of lamps.
    fn blocked(&self, from: Vec3, to: Vec3, shadow: bool) -> bool {
        self.wall_between(from, to, shadow).is_some()
    }

    /// Whether this wall is in the way.
    fn stops(&self, wall: usize, from: Vec3, way: Vec3) -> bool {
        let w = &self.walls[wall];
        meets(from, way, w.corner, w.sides).is_some_and(|t| t > 1e-4 && t < 0.9995)
    }

    /// The first wall found between two places, if there is one.
    fn wall_between(&self, from: Vec3, to: Vec3, shadow: bool) -> Option<usize> {
        let way = to - from;
        let found = Cell::new(None);
        // Straight along an axis, this is infinite, which is fine.
        let by = way.recip();
        self.tree.any(
            |n| n.enter(from, by, 1.0).is_some(),
            |i| {
                let stops = (!shadow || self.walls[i].shadow) && self.stops(i, from, way);
                if stops {
                    found.set(Some(i));
                }
                stops
            },
        );
        found.get()
    }

    /// How much of a lamp is seen from a place, from 0 to 1. `last` is the
    /// wall that was in the way last: often it still is.
    fn seen(&self, s: &Source, light: f32, place: &mut Place, last: &Cell<Option<usize>>) -> f32 {
        let clear = |from: Vec3, to: Vec3| {
            if last.get().is_some_and(|w| self.stops(w, from, to - from)) {
                return false;
            }
            let wall = self.wall_between(from, to, true);
            if wall.is_some() {
                last.set(wall);
            }
            wall.is_none()
        };
        if light < LITTLE {
            return clear(place.p, s.at) as u8 as f32;
        }
        if s.out.is_some() {
            // One of many beside each other: together they are soft.
            let from = place.spot(self, s.number % FIRST);
            return clear(from, s.at) as u8 as f32;
        }
        let mut lines = |some: std::ops::Range<usize>| {
            some.filter(|&i| {
                let from = place.spot(self, i);
                // The half of the ball that faces the place.
                let away = ball(i).dot(from - s.at) < 0.0;
                let k = i + if away { LINES } else { 0 };
                let open = s.open >> k & 1 == 1;
                clear(from, if open { s.part(k) } else { s.at })
            })
            .count()
        };
        let first = lines(0..FIRST);
        if first == 0 || first == FIRST {
            return (first / FIRST) as f32;
        }
        (first + lines(FIRST..LINES)) as f32 / LINES as f32
    }

    /// The light of all the lamps on a place, not yet [`eased`].
    fn lamps_at(&self, n: Option<Vec3>, sources: &[Near], place: &mut Place) -> Vec3 {
        let mut sum = Vec3::ZERO;
        for (s, last) in sources {
            let light = s.on(place.p, n);
            let most = light.max_element();
            if most >= FAINT {
                sum += light * self.seen(s, most, place, last);
            }
        }
        sum
    }

    fn sky_at(&self, p: Vec3, looks: &[Vec3]) -> f32 {
        let seen = looks
            .iter()
            .filter(|d| !self.blocked(p, p + **d * SKY, false))
            .count();
        seen as f32 / looks.len() as f32
    }

    /// The light on something in the air at `p`: red, green and blue, and
    /// how much of the sky it sees.
    pub fn at(&self, p: Vec3) -> [f32; 4] {
        let near: Vec<Near> = self.sources.iter().map(|s| (s, Cell::new(None))).collect();
        let mut looks = around(Vec3::Y, LOOKS);
        looks.extend(around(Vec3::NEG_Y, LOOKS));
        ease(self.lamps_at(None, &near, &mut Place::new(p, [Vec3::ZERO; 2])))
            .extend(self.sky_at(p, &looks))
            .to_array()
    }

    /// Works out the light on `faces`.
    pub fn bake(&self, faces: &[Faces]) -> Baked {
        let mut charts = Vec::new();
        let mut corners: Vec<Vec<Corner>> = Vec::new();
        for (i, f) in faces.iter().enumerate() {
            corners.push(vec![Corner::default(); f.positions.len()]);
            split(i, f, &mut charts);
        }
        // The places on the flat faces go into one picture.
        let mut apart = APART;
        let size = loop {
            for c in &mut charts {
                c.measure(apart);
            }
            if let Some(size) = pack(&mut charts) {
                break size;
            }
            apart *= 1.25;
        };
        let direct = each(charts.len(), |i| {
            self.chart(&charts[i], &faces[charts[i].faces])
        });
        let bounce = Bounce::new(faces, &charts, &direct);
        let done = each(charts.len(), |i| {
            let c = &charts[i];
            let back = self.thrown_back(c, &faces[c.faces], &bounce);
            let all = direct[i].iter().zip(back);
            let all = all.map(|(l, back)| {
                let l = glam::Vec4::from(*l);
                ease(l.truncate() + back).extend(l.w).to_array()
            });
            all.collect::<Vec<_>>()
        });
        let mut pixels = vec![[0.0; 4]; size[0] * size[1]];
        for (i, light) in done.into_iter().enumerate() {
            let c = &charts[i];
            let f = &faces[c.faces];
            match &c.flat {
                Some(flat) => {
                    for (row, from) in light.chunks_exact(flat.wide).enumerate() {
                        let to = (flat.at[1] + row) * size[0] + flat.at[0];
                        pixels[to..to + flat.wide].copy_from_slice(from);
                    }
                    let whole = Vec2::new(size[0] as f32, size[1] as f32);
                    let first = Vec2::new(flat.at[0] as f32, flat.at[1] as f32) + 0.5;
                    let cells = Vec2::new(flat.wide as f32, flat.high as f32) - 1.0;
                    for &v in &c.vertices {
                        let p = flat.across(Vec3::from(f.positions[v as usize]));
                        let on = (p - flat.min) / (flat.max - flat.min).max(Vec2::splat(1e-6));
                        corners[c.faces][v as usize].spot =
                            ((first + on.clamp(Vec2::ZERO, Vec2::ONE) * cells) / whole).to_array();
                    }
                }
                None => {
                    for (&v, light) in c.vertices.iter().zip(light) {
                        corners[c.faces][v as usize].light = light;
                    }
                }
            }
        }
        Baked {
            size: size.map(|v| v as u32),
            pixels,
            corners,
            bounce,
        }
    }

    /// The light of lamps on one chart, not yet [`eased`], and the sky: for
    /// its rows of places, or its corners.
    fn chart(&self, c: &Chart, f: &Faces) -> Vec<[f32; 4]> {
        let at = |v: u32| Vec3::from(f.positions[v as usize]);
        let (mut min, mut max) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for &v in &c.vertices {
            (min, max) = (min.min(at(v)), max.max(at(v)));
        }
        let n = c.normal;
        let front = c.vertices.first().map_or(0.0, |v| n.dot(at(*v)));
        let near: Vec<Near> = self
            .sources
            .iter()
            .filter(|s| {
                let d = s.at - s.at.clamp(min, max);
                d.length_squared() < s.reach * s.reach && (c.flat.is_none() || n.dot(s.at) > front)
            })
            .map(|s| (s, Cell::new(None)))
            .collect();
        let Some(flat) = &c.flat else {
            let all = c.vertices.iter().map(|&v| {
                let n = Vec3::from(f.normals[v as usize]);
                let p = at(v) + n * OFF;
                self.lamps_at(Some(n), &near, &mut Place::new(p, [Vec3::ZERO; 2]))
                    .extend(self.sky_at(p, &around(n, LOOKS)))
                    .to_array()
            });
            return all.collect();
        };
        let looks = around(n, LOOKS);
        let triangles = c.outline(flat, f);
        let middle = triangles.iter().flatten().sum::<Vec2>() / (triangles.len() * 3) as f32;
        let step = (flat.max - flat.min)
            / Vec2::new(flat.wide as f32 - 1.0, flat.high as f32 - 1.0).max(Vec2::ONE);
        let mut out = vec![None; flat.wide * flat.high];
        for y in 0..flat.high {
            for x in 0..flat.wide {
                let want = flat.min + step * Vec2::new(x as f32, y as f32);
                let on = nearest(&triangles, want);
                if on.distance(want) > step.max_element() * 1.5 {
                    continue;
                }
                // Not right on an edge, where another wall starts.
                let on = on + (middle - on).clamp_length_max(0.02);
                let p = flat.back(on, front) + n * OFF;
                if self.inside(p) {
                    continue;
                }
                let sides = [flat.u * step.x, flat.v * step.y].map(|v| v * AROUND);
                let light = self.lamps_at(Some(n), &near, &mut Place::new(p, sides));
                let sky = self.sky_at(p, &looks);
                out[y * flat.wide + x] = Some(light.extend(sky).to_array());
            }
        }
        spread(&mut out, flat.wide);
        out.into_iter().map(Option::unwrap_or_default).collect()
    }

    /// The light that lit surfaces throw back on one chart, for the same
    /// places. It changes slowly, so it is worked out for fewer of them.
    fn thrown_back(&self, c: &Chart, f: &Faces, bounce: &Bounce) -> Vec<Vec3> {
        let at = |v: u32| Vec3::from(f.positions[v as usize]);
        if bounce.dark {
            let places = c.flat.as_ref().map(|f| f.wide * f.high);
            return vec![Vec3::ZERO; places.unwrap_or(c.vertices.len())];
        }
        let Some(flat) = &c.flat else {
            let all = c.vertices.iter().map(|&v| {
                let n = Vec3::from(f.normals[v as usize]);
                bounce.on(at(v) + n * OFF, &around(n, BOUNCE_LOOKS))
            });
            return all.collect();
        };
        let n = c.normal;
        let front = n.dot(at(c.vertices[0]));
        let triangles = c.outline(flat, f);
        let looks = around(n, BOUNCE_LOOKS);
        let [wide, high] = flat.coarse();
        let step = flat.step([wide, high]);
        let mut out = vec![None; wide * high];
        for (i, out) in out.iter_mut().enumerate() {
            let want = flat.min + step * Vec2::new((i % wide) as f32, (i / wide) as f32);
            let on = nearest(&triangles, want);
            if on.distance(want) > step.max_element() * 1.5 {
                continue;
            }
            // Off the edge, where it would look along another wall.
            let middle = (flat.min + flat.max) / 2.0;
            let on = on + (middle - on).clamp_length_max(0.1);
            let p = flat.back(on, front) + n * OFF;
            if !self.inside(p) {
                *out = Some(bounce.on(p, &looks).extend(0.0).to_array());
            }
        }
        spread(&mut out, wide);
        let light: Vec<Vec3> = out
            .into_iter()
            .map(|l| glam::Vec4::from(l.unwrap_or_default()).truncate())
            .collect();
        let of = |x: usize, y: usize| {
            let at = |i: usize, n: usize, all: usize| {
                let t = i as f32 / (n - 1) as f32 * (all - 1) as f32;
                let low = (t as usize).min(all - 2);
                (low, t - low as f32)
            };
            let (x, tx) = at(x, flat.wide, wide);
            let (y, ty) = at(y, flat.high, high);
            let row = |y: usize| light[y * wide + x].lerp(light[y * wide + x + 1], tx);
            row(y).lerp(row(y + 1), ty)
        };
        (0..flat.wide * flat.high)
            .map(|i| of(i % flat.wide, i / flat.wide))
            .collect()
    }
}

/// Does `work` for each number under `n`, on many threads.
fn each<T: Send>(n: usize, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    // Leaves the window some room to stay smooth.
    let threads = threads.saturating_sub(2).max(1);
    let some = || {
        let mut done = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= n {
                return done;
            }
            done.push((i, work(i)));
        }
    };
    let mut all: Vec<(usize, T)> = std::thread::scope(|s| {
        let all: Vec<_> = (0..threads).map(|_| s.spawn(some)).collect();
        all.into_iter()
            .flat_map(|t| t.join().expect("the light can be worked out"))
            .collect()
    });
    all.sort_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, t)| t).collect()
}

/// Light as it is shown, which keeps its colour. See [`eased`].
fn ease(light: Vec3) -> Vec3 {
    let most = light.max_element();
    light * (eased(most) / most.max(1e-6))
}

/// A lamp, and the wall that hid it last.
type Near<'a> = (&'a Source, Cell<Option<usize>>);

/// The places the lines to a lamp start from: a small patch around one place,
/// so that a shadow's edge has no steps.
struct Place {
    p: Vec3,
    /// How far the patch goes along the surface, from side to side.
    sides: [Vec3; 2],
    /// Those that were asked for.
    spots: Vec<Vec3>,
}

impl Place {
    fn new(p: Vec3, sides: [Vec3; 2]) -> Self {
        Self {
            p,
            sides,
            spots: Vec::new(),
        }
    }

    fn spot(&mut self, lights: &Lights, i: usize) -> Vec3 {
        if self.sides == [Vec3::ZERO; 2] {
            return self.p;
        }
        while self.spots.len() <= i {
            let i = self.spots.len() as f32 + 1.0;
            // Any first few of these are spread out well.
            let [x, y] = [0.754_877_7, 0.569_840_3].map(|k: f32| (0.5 + i * k).fract() - 0.5);
            let q = self.p + self.sides[0] * x + self.sides[1] * y;
            // Not inside or behind another wall.
            let free = !lights.inside(q) && !lights.blocked(self.p, q, true);
            self.spots.push(if free { q } else { self.p });
        }
        self.spots[i]
    }
}

/// One of the ways out of a ball. Any first few are spread out well.
fn ball(i: usize) -> Vec3 {
    let up = 1.0 - 2.0 * ((i as f32 + 0.5) * 0.618_034).fract();
    let a = i as f32 * 2.399_963 * 1.7;
    let r = (1.0 - up * up).sqrt();
    Vec3::new(a.cos() * r, up, a.sin() * r)
}

/// Where the way from `from` meets a triangle, from 0 to 1.
fn meets(from: Vec3, way: Vec3, corner: Vec3, [u, v]: [Vec3; 2]) -> Option<f32> {
    let p = way.cross(v);
    let det = u.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let s = from - corner;
    let x = s.dot(p) / det;
    let q = s.cross(u);
    let y = way.dot(q) / det;
    (x >= -1e-5 && y >= -1e-5 && x + y <= 1.000_01).then(|| v.dot(q) / det)
}

/// The lit surfaces of a level, to ask what light they throw back.
#[derive(Debug, Clone, Default)]
pub struct Bounce {
    tree: Arc<Tree>,
    /// In the order of `tree`.
    faces: Vec<Lit>,
    flats: Vec<LitFlat>,
    /// No lamps shine on anything.
    dark: bool,
}

#[derive(Debug, Clone, Copy)]
struct Lit {
    corner: Vec3,
    sides: [Vec3; 2],
    normal: Vec3,
    /// What it throws back, or which of the flats knows.
    light: Result<Vec3, u32>,
}

/// What a flat face throws back, in rows of places.
#[derive(Debug, Clone)]
struct LitFlat {
    u: Vec3,
    v: Vec3,
    min: Vec2,
    step: Vec2,
    wide: usize,
    light: Vec<Vec3>,
}

impl Bounce {
    fn new(faces: &[Faces], charts: &[Chart], direct: &[Vec<[f32; 4]>]) -> Self {
        let back = |l: &[f32; 4]| ease(glam::Vec4::from(*l).truncate()) * THROWN_BACK;
        let mut all: Vec<Lit> = Vec::new();
        let mut flats = Vec::new();
        let mut dark = true;
        for (c, direct) in charts.iter().zip(direct) {
            dark &= direct.iter().all(|l| l[0].max(l[1]).max(l[2]) < FAINT);
            let f = &faces[c.faces];
            let at = |v: u32| Vec3::from(f.positions[v as usize]);
            let mut add = |t: &[u32; 3], light| {
                let [a, b, c] = t.map(at);
                all.push(Lit {
                    corner: a,
                    sides: [b - a, c - a],
                    normal: t.iter().map(|&v| Vec3::from(f.normals[v as usize])).sum(),
                    light,
                });
            };
            let Some(flat) = &c.flat else {
                let of: HashMap<u32, Vec3> = c
                    .vertices
                    .iter()
                    .zip(direct)
                    .map(|(&v, l)| (v, back(l)))
                    .collect();
                for t in &c.triangles {
                    let sum: Vec3 = t.iter().map(|v| of[v]).sum();
                    add(t, Ok(sum / 3.0));
                }
                continue;
            };
            let [wide, high] = flat.coarse();
            let mut sum = vec![(Vec3::ZERO, 0.0); wide * high];
            for (i, l) in direct.iter().enumerate() {
                let to = |i: usize, n: usize, all: usize| {
                    (i as f32 / (n - 1) as f32 * (all - 1) as f32).round() as usize
                };
                let x = to(i % flat.wide, flat.wide, wide);
                let y = to(i / flat.wide, flat.high, high);
                let s = &mut sum[y * wide + x];
                *s = (s.0 + back(l), s.1 + 1.0);
            }
            for t in &c.triangles {
                add(t, Err(flats.len() as u32));
            }
            flats.push(LitFlat {
                u: flat.u,
                v: flat.v,
                min: flat.min,
                step: flat.step([wide, high]),
                wide,
                light: sum.iter().map(|(l, n)| *l / f32::max(*n, 1.0)).collect(),
            });
        }
        let boxes: Vec<Aabb> = all
            .iter()
            .map(|f| {
                let [a, b, c] = [f.corner, f.corner + f.sides[0], f.corner + f.sides[1]];
                Aabb::new(a.min(b).min(c), a.max(b).max(c))
            })
            .collect();
        let tree = Tree::new(&boxes);
        Self {
            faces: tree.order.iter().map(|&i| all[i as usize]).collect(),
            tree: Arc::new(tree),
            flats,
            dark,
        }
    }

    /// The light that comes to `p` from the surfaces that `looks` meet.
    fn on(&self, p: Vec3, looks: &[Vec3]) -> Vec3 {
        let sum: Vec3 = looks.iter().map(|d| self.from(p, *d)).sum();
        sum / looks.len() as f32
    }

    /// The light thrown back on something in the air at `p`.
    pub fn at(&self, p: Vec3) -> Vec3 {
        let mut looks = around(Vec3::Y, LOOKS);
        looks.extend(around(Vec3::NEG_Y, LOOKS));
        self.on(p, &looks)
    }

    /// The light of the first surface on the way.
    fn from(&self, p: Vec3, way: Vec3) -> Vec3 {
        let (t, i) = self.tree.first(p, way, |i| {
            let f = &self.faces[i];
            meets(p, way, f.corner, f.sides).filter(|t| *t > 1e-4)
        });
        let Some(f) = self.faces.get(i) else {
            return Vec3::ZERO;
        };
        if f.normal.dot(way) >= 0.0 {
            return Vec3::ZERO;
        }
        match f.light {
            Ok(light) => light,
            Err(i) => {
                let flat = &self.flats[i as usize];
                let q = p + way * t;
                let at = Vec2::new(flat.u.dot(q), flat.v.dot(q)) - flat.min;
                let at = (at / flat.step.max(Vec2::splat(1e-6))).round();
                let high = flat.light.len() / flat.wide;
                let x = (at.x.max(0.0) as usize).min(flat.wide - 1);
                let y = (at.y.max(0.0) as usize).min(high - 1);
                flat.light[y * flat.wide + x]
            }
        }
    }
}

/// Fills places without light, such as those under a wall, from the darkest
/// one beside them: the other side of that wall can be a brighter room, and
/// its light must not come through.
fn spread(places: &mut [Option<[f32; 4]>], wide: usize) {
    let high = places.len() / wide;
    if places.iter().all(Option::is_none) {
        return;
    }
    let mut empty: Vec<usize> = (0..places.len()).filter(|i| places[*i].is_none()).collect();
    while !empty.is_empty() {
        let mut found = Vec::new();
        empty.retain(|&i| {
            let (x, y) = (i % wide, i / wide);
            let mut least: Option<glam::Vec4> = None;
            for y in y.saturating_sub(1)..(y + 2).min(high) {
                for x in x.saturating_sub(1)..(x + 2).min(wide) {
                    if let Some(l) = places[y * wide + x] {
                        let l = glam::Vec4::from(l);
                        least = Some(least.map_or(l, |m| m.min(l)));
                    }
                }
            }
            found.extend(least.map(|l| (i, l.to_array())));
            least.is_none()
        });
        for (i, l) in found {
            places[i] = Some(l);
        }
    }
}

/// The point of some triangles nearest to `p`.
fn nearest(triangles: &[[Vec2; 3]], p: Vec2) -> Vec2 {
    let mut best = (f32::INFINITY, p);
    for t in triangles {
        let side = |a: Vec2, b: Vec2| (b - a).perp_dot(p - a);
        let s = [side(t[0], t[1]), side(t[1], t[2]), side(t[2], t[0])];
        if s.iter().all(|v| *v >= 0.0) || s.iter().all(|v| *v <= 0.0) {
            return p;
        }
        for i in 0..3 {
            let (a, b) = (t[i], t[(i + 1) % 3]);
            let ab = b - a;
            let k = ((p - a).dot(ab) / ab.length_squared().max(1e-12)).clamp(0.0, 1.0);
            let q = a + ab * k;
            let d = q.distance_squared(p);
            if d < best.0 {
                best = (d, q);
            }
        }
    }
    best.1
}

/// Ways to look from a surface that faces `n`, more of them straight out, as
/// those count more.
fn around(n: Vec3, many: usize) -> Vec<Vec3> {
    let (u, v) = n.any_orthonormal_pair();
    (0..many)
        .map(|i| {
            let r = ((i as f32 + 0.5) / many as f32).sqrt();
            let a = i as f32 * 2.399_963;
            let up = (1.0 - r * r).max(0.0).sqrt();
            u * a.cos() * r + v * a.sin() * r + n * up
        })
        .collect()
}

/// Triangles to light, as the renderer has them.
pub struct Faces<'a> {
    pub positions: &'a [[f32; 3]],
    pub normals: &'a [[f32; 3]],
    pub indices: &'a [u32],
}

/// The light on some faces.
#[derive(Debug, Clone, Default)]
pub struct Baked {
    /// Width and height of the picture of the light.
    pub size: [u32; 2],
    /// Red, green and blue, and how much of the sky is seen.
    pub pixels: Vec<[f32; 4]>,
    /// For each of the faces, for each corner.
    pub corners: Vec<Vec<Corner>>,
    /// What the lit surfaces throw back.
    pub bounce: Bounce,
}

/// Where the light of a corner is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Corner {
    /// The light itself, on bent faces.
    pub light: [f32; 4],
    /// Its place in the picture, from 0 to 1. Less than 0 on bent faces.
    pub spot: [f32; 2],
}

/// No lamps, and all of the sky.
impl Default for Corner {
    fn default() -> Self {
        Self {
            light: [0.0, 0.0, 0.0, 1.0],
            spot: [-1.0; 2],
        }
    }
}

/// Triangles that share corners.
struct Chart {
    /// Which of the faces they are from.
    faces: usize,
    vertices: Vec<u32>,
    triangles: Vec<[u32; 3]>,
    normal: Vec3,
    /// `None` for bent ones.
    flat: Option<Flat>,
}

/// Where the places on a flat face are.
#[derive(Default)]
struct Flat {
    u: Vec3,
    v: Vec3,
    n: Vec3,
    min: Vec2,
    max: Vec2,
    wide: usize,
    high: usize,
    /// In the picture.
    at: [usize; 2],
}

impl Flat {
    fn across(&self, p: Vec3) -> Vec2 {
        Vec2::new(self.u.dot(p), self.v.dot(p))
    }

    fn back(&self, p: Vec2, height: f32) -> Vec3 {
        self.u * p.x + self.v * p.y + self.n * height
    }

    /// How many places it has for light thrown back.
    fn coarse(&self) -> [usize; 2] {
        let size = (self.max - self.min) / BOUNCE_APART;
        [(size.x, self.wide), (size.y, self.high)]
            .map(|(n, all)| (n.ceil() as usize + 1).clamp(2, all.max(2)))
    }

    fn step(&self, places: [usize; 2]) -> Vec2 {
        (self.max - self.min) / Vec2::from(places.map(|n| n as f32 - 1.0))
    }
}

impl Chart {
    /// Its triangles, flat.
    fn outline(&self, flat: &Flat, f: &Faces) -> Vec<[Vec2; 3]> {
        let at = |v: u32| flat.across(Vec3::from(f.positions[v as usize]));
        self.triangles.iter().map(|t| t.map(at)).collect()
    }

    fn measure(&mut self, apart: f32) {
        let Some(f) = &mut self.flat else { return };
        let along = |len: f32| ((len / apart).ceil() as usize + 1).clamp(2, MOST_ALONG);
        let size = f.max - f.min;
        (f.wide, f.high) = (along(size.x), along(size.y));
    }
}

/// Splits faces into charts.
fn split(faces: usize, f: &Faces, out: &mut Vec<Chart>) {
    let mut from: Vec<u32> = (0..f.positions.len() as u32).collect();
    fn root(from: &mut [u32], mut i: u32) -> u32 {
        while from[i as usize] != i {
            from[i as usize] = from[from[i as usize] as usize];
            i = from[i as usize];
        }
        i
    }
    for t in f.indices.as_chunks::<3>().0 {
        let a = root(&mut from, t[0]);
        for &b in &t[1..] {
            let b = root(&mut from, b);
            from[b as usize] = a;
        }
    }
    let first = out.len();
    let mut chart_of = vec![usize::MAX; f.positions.len()];
    let mut taken = vec![false; f.positions.len()];
    for t in f.indices.as_chunks::<3>().0 {
        let r = root(&mut from, t[0]) as usize;
        if chart_of[r] == usize::MAX {
            chart_of[r] = out.len();
            out.push(Chart {
                faces,
                vertices: Vec::new(),
                triangles: Vec::new(),
                normal: Vec3::from(f.normals[t[0] as usize]),
                flat: None,
            });
        }
        let c = &mut out[chart_of[r]];
        c.triangles.push([t[0], t[1], t[2]]);
        for &v in t {
            if !std::mem::replace(&mut taken[v as usize], true) {
                c.vertices.push(v);
            }
        }
    }
    for c in &mut out[first..] {
        let n = c.normal;
        let at = |v: u32| Vec3::from(f.positions[v as usize]);
        let height = n.dot(at(c.vertices[0]));
        let flat = n != Vec3::ZERO
            && c.vertices.iter().all(|&v| {
                (n.dot(at(v)) - height).abs() < 0.01
                    && n.dot(Vec3::from(f.normals[v as usize])) > 0.999
            });
        if !flat {
            continue;
        }
        // Level where it can be, so the picture's rows follow the walls.
        let u = n.cross(Vec3::Y).try_normalize().unwrap_or(Vec3::X);
        let mut flat = Flat {
            u,
            v: n.cross(u).normalize(),
            n,
            min: Vec2::INFINITY,
            max: Vec2::NEG_INFINITY,
            ..Flat::default()
        };
        for &v in &c.vertices {
            let p = flat.across(at(v));
            (flat.min, flat.max) = (flat.min.min(p), flat.max.max(p));
        }
        c.flat = Some(flat);
    }
}

/// Lays the flat charts beside each other in rows, and gives the size of the
/// picture. `None` when they do not fit.
fn pack(charts: &mut [Chart]) -> Option<[usize; 2]> {
    let mut flats: Vec<&mut Flat> = charts.iter_mut().filter_map(|c| c.flat.as_mut()).collect();
    flats.sort_by_key(|f| std::cmp::Reverse((f.high, f.wide)));
    let area: usize = flats.iter().map(|f| f.wide * f.high).sum();
    let mut wide = 64;
    while wide * wide < area + area / 8 {
        wide *= 2;
    }
    let widest = flats.iter().map(|f| f.wide).max().unwrap_or(1);
    let wide = wide.max(widest.next_power_of_two()).min(LARGEST);
    let (mut x, mut y, mut row) = (0, 0, 0);
    for f in flats {
        if x + f.wide > wide {
            (x, y, row) = (0, y + row, 0);
        }
        row = row.max(f.high);
        f.at = [x, y];
        x += f.wide;
    }
    let high = (y + row).max(1);
    (high <= LARGEST).then_some([wide, high])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::build;
    use crate::level::{Block, Lamp, Preset};
    use crate::material::Skin;

    fn block(name: &str, at: [f32; 3], size: [f32; 3]) -> Piece {
        Piece::Block(Block {
            name: name.into(),
            x: at[0],
            y: at[1],
            z: at[2],
            w: size[0],
            h: size[1],
            d: size[2],
            ..Block::default()
        })
    }

    fn lamp(at: [f32; 3], power: f32) -> Lamp {
        Lamp {
            name: "lamp".into(),
            x: at[0],
            y: at[1],
            z: at[2],
            color: [1.0; 3],
            power,
            ..Lamp::default()
        }
    }

    fn lights(l: &Level) -> Lights {
        Lights::new(l, &build(l), |_| [1.0; 3])
    }

    /// The light on a point of the floor, whose top is at 0.
    fn on_floor(l: &Level, x: f32, z: f32) -> [f32; 4] {
        let s = 0.5;
        let positions = [
            [x - s, 0.0, z + s],
            [x + s, 0.0, z + s],
            [x + s, 0.0, z - s],
        ];
        let faces = Faces {
            positions: &positions,
            normals: &[[0.0, 1.0, 0.0]; 3],
            indices: &[0, 1, 2],
        };
        let b = lights(l).bake(&[faces]);
        // A corner's place in the picture is the middle of a pixel.
        let [u, v] = b.corners[0][0].spot;
        let at = |t: f32, n: u32| ((t * n as f32) as usize).min(n as usize - 1);
        b.pixels[at(v, b.size[1]) * b.size[0] as usize + at(u, b.size[0])]
    }

    #[test]
    fn light_gets_weaker_with_distance_and_walls_stop_it() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces
            .push(block("floor", [0.0, -1.0, 0.0], [40.0, 1.0, 40.0]));
        l.pieces.push(Piece::Lamp(lamp([0.0, 2.0, 0.0], 4.0)));
        let under = on_floor(&l, 0.5, -0.5);
        assert!((under[0] - 1.0).abs() < 0.1, "{under:?}");
        let away = on_floor(&l, 6.5, -0.5);
        assert!(away[0] > 0.01 && away[0] < under[0] / 5.0, "{away:?}");
        assert!(under[3] > 0.99, "all of the sky: {under:?}");
        // A wall between them.
        l.pieces
            .push(block("wall", [3.0, 0.0, 0.0], [0.3, 4.0, 40.0]));
        assert_eq!(on_floor(&l, 6.5, -0.5)[0], 0.0);
        assert_eq!(on_floor(&l, 0.5, -0.5)[0], under[0]);
        // A roof over it all hides the sky, but not the lamp under it.
        l.pieces
            .push(block("roof", [0.0, 4.0, 0.0], [400.0, 0.3, 400.0]));
        let inside = on_floor(&l, 0.5, -0.5);
        assert!(inside[3] < 0.1 && inside[0] == under[0], "{inside:?}");
    }

    #[test]
    fn a_beam_lights_only_what_it_points_at() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(Piece::Lamp(Lamp {
            beam: 40.0,
            ..lamp([0.0, 4.0, 0.0], 16.0)
        }));
        assert!(on_floor(&l, 0.5, -0.5)[0] > 0.8);
        assert_eq!(on_floor(&l, 4.5, -0.5)[0], 0.0);
        // Turned to the east.
        if let Piece::Lamp(p) = &mut l.pieces[0] {
            (p.facing, p.pitch) = (90.0, -45.0);
        }
        assert_eq!(on_floor(&l, 0.5, -0.5)[0], 0.0);
        assert!(on_floor(&l, 4.5, -0.5)[0] > 0.2);
    }

    #[test]
    fn a_surface_can_give_light() {
        let mut l = Level::new("t", Preset::Fps);
        l.materials.push(Material {
            name: "panel".into(),
            light: 3.0,
            ..Material::default()
        });
        assert!(gives_light(&l));
        let mut panel = block("panel", [0.0, 3.0, 0.0], [2.0, 0.2, 2.0]);
        if let Piece::Block(b) = &mut panel {
            b.skins.push(Skin {
                material: "panel".into(),
                ..Skin::default()
            });
        }
        l.pieces.push(panel);
        let under = on_floor(&l, 0.5, -0.5);
        // 4 m² at 3 m, seen from both ends nearly straight on.
        assert!(under[0] > 0.9 && under[0] < 1.34, "{under:?}");
    }

    #[test]
    fn a_bent_face_has_the_light_at_its_corners() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(Piece::Lamp(lamp([0.0, 2.0, 0.0], 4.0)));
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let faces = Faces {
            positions: &[[0.0, 0.0, 0.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]],
            normals: &[[0.0, 1.0, 0.0], [0.0, 1.0, 0.0], [s, s, 0.0]],
            indices: &[0, 1, 2],
        };
        let b = lights(&l).bake(&[faces]);
        assert!(b.corners[0].iter().all(|c| c.spot[0] < 0.0));
        assert!(b.corners[0][0].light[0] > b.corners[0][2].light[0]);
    }

    #[test]
    fn a_lamp_near_a_wall_makes_no_flat_disc() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces
            .push(block("floor", [0.0, -1.0, 0.0], [40.0, 1.0, 40.0]));
        l.pieces.push(Piece::Lamp(lamp([0.0, 0.5, 0.0], 6.0)));
        let row: Vec<f32> = (0..12)
            .map(|i| on_floor(&l, 0.25 * i as f32 + 0.6, -0.5)[0])
            .collect();
        assert!(row[0] < BRIGHTEST, "{row:?}");
        // Darker with every step away from the lamp.
        assert!(row.windows(2).all(|w| w[1] < w[0]), "{row:?}");
    }

    /// The light along the floor behind a block, from its shadow outward.
    fn row(l: &Level) -> Vec<f32> {
        (0..24)
            .map(|i| on_floor(l, 0.5 + 3.5, 0.5 * 0.25 * i as f32 - 0.5)[0])
            .collect()
    }

    #[test]
    fn a_shadow_of_a_lamp_has_a_soft_edge_and_thin_bars_throw_none() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces
            .push(block("floor", [0.0, -1.0, 0.0], [40.0, 1.0, 40.0]));
        l.pieces.push(Piece::Lamp(lamp([0.0, 2.0, 0.0], 4.0)));
        let open = row(&l);
        l.pieces
            .push(block("bar", [1.5, 0.0, 0.0], [0.1, 3.0, 0.1]));
        assert_eq!(row(&l), open);
        l.pieces
            .push(block("crate", [2.0, 0.0, 0.0], [0.5, 3.0, 1.0]));
        let part: Vec<f32> = row(&l).iter().zip(&open).map(|(a, b)| a / b).collect();
        assert_eq!(part[0], 0.0, "{part:?}");
        assert!(part[23] > 0.999, "{part:?}");
        let between = part.iter().filter(|p| **p > 0.05 && **p < 0.95).count();
        assert!(between >= 3, "{part:?}");
        assert!(part.windows(2).all(|w| w[1] > w[0] - 0.13), "{part:?}");
    }

    #[test]
    fn lit_surfaces_throw_light_back_into_the_shadow() {
        let mut l = Level::new("t", Preset::Fps);
        for (name, at, size) in [
            ("floor", [0.0, -1.0, 0.0], [12.0, 1.0, 12.0]),
            ("wall", [-2.0, 0.0, 0.0], [0.2, 6.0, 12.0]),
            ("crate", [2.0, 0.0, 0.0], [0.5, 1.5, 4.0]),
        ] {
            l.pieces.push(block(name, at, size));
        }
        l.pieces.push(Piece::Lamp(lamp([0.0, 1.0, 0.0], 40.0)));
        let b = build(&l);
        let mut mesh = Mesh::default();
        b.solids.iter().for_each(|s| s.shape.mesh(&mut mesh));
        let faces = Faces {
            positions: &mesh.positions,
            normals: &mesh.normals,
            indices: &mesh.indices,
        };
        let lights = Lights::new(&l, &b, |_| [1.0; 3]);
        let baked = lights.bake(&[faces]);
        // Behind the crate, high enough to see the lit wall.
        let p = Vec3::new(3.0, 1.2, 0.0);
        assert_eq!(lights.at(p)[0], 0.0);
        assert!(baked.bounce.at(p).x > 0.01, "{:?}", baked.bounce.at(p));
        // Nothing comes through the wall.
        assert_eq!(baked.bounce.at(Vec3::new(-3.0, 1.0, 0.0)).x, 0.0);
    }

    #[test]
    fn light_does_not_come_through_a_wall_along_the_floor_under_it() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces
            .push(block("floor", [0.0, -1.0, 0.0], [40.0, 1.0, 40.0]));
        l.pieces
            .push(block("wall", [0.0, 0.0, 0.0], [0.25, 20.0, 40.0]));
        l.pieces.push(Piece::Lamp(lamp([-1.5, 2.0, 0.0], 6.0)));
        // One floor on both sides of the wall.
        let faces = Faces {
            positions: &[
                [-4.0, 0.0, 4.0],
                [4.0, 0.0, 4.0],
                [4.0, 0.0, -4.0],
                [-4.0, 0.0, -4.0],
            ],
            normals: &[[0.0, 1.0, 0.0]; 4],
            indices: &[0, 1, 2, 0, 2, 3],
        };
        let b = lights(&l).bake(&[faces]);
        let [a, c] = [0, 2].map(|i: usize| Vec2::from(b.corners[0][i].spot));
        let size = Vec2::new(b.size[0] as f32, b.size[1] as f32);
        let at = |x: f32| {
            let p = ((a + (c - a) * Vec2::new((x + 4.0) / 8.0, 0.5)) * size).as_uvec2();
            b.pixels[(p.y * b.size[0] + p.x) as usize][0]
        };
        assert!(at(-0.5) > 0.5, "{}", at(-0.5));
        for x in [0.0, 0.13, 0.25, 0.5] {
            assert!(at(x) < 0.02, "{} at {x}", at(x));
        }
    }
}

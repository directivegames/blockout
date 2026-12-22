//! Turns pieces into shapes: boxes, wedges, cylinders and free-form solids,
//! each with the piece it came from and its role. The renderer, the physics, the checks,
//! the plan image and the export all read these shapes.

use std::collections::BTreeSet;
use std::sync::Arc;

use glam::{Vec2, Vec3};

use crate::hull::{Cover, Hull, curve_hulls};
use crate::level::{Dir, Level, Piece, Role, Room};
use crate::material::{by_name, only_light};

/// Floor and ceiling slabs are this thick.
pub const SLAB: f32 = 0.2;

/// What a hole leaves of a box is gone when it is thinner than this.
const THINNEST: f32 = 1e-3;

/// An axis-aligned box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn new(min: Vec3, max: Vec3) -> Self {
        Self {
            min: min.min(max),
            max: min.max(max),
        }
    }

    /// A box from the centre of its footprint, the height of its bottom and
    /// its size.
    pub fn footprint(x: f32, y: f32, z: f32, w: f32, h: f32, d: f32) -> Self {
        Self::new(
            Vec3::new(x - w / 2.0, y, z - d / 2.0),
            Vec3::new(x + w / 2.0, y + h, z + d / 2.0),
        )
    }

    pub const EMPTY: Aabb = Aabb {
        min: Vec3::splat(f32::INFINITY),
        max: Vec3::splat(f32::NEG_INFINITY),
    };

    pub fn is_empty(&self) -> bool {
        self.min.x >= self.max.x || self.min.y >= self.max.y || self.min.z >= self.max.z
    }

    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }

    pub fn center(&self) -> Vec3 {
        (self.min + self.max) / 2.0
    }

    pub fn volume(&self) -> f32 {
        let s = self.size().max(Vec3::ZERO);
        s.x * s.y * s.z
    }

    pub fn union(&self, other: &Aabb) -> Aabb {
        Aabb {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    pub fn intersection(&self, other: &Aabb) -> Aabb {
        Aabb {
            min: self.min.max(other.min),
            max: self.max.min(other.max),
        }
    }

    /// The boxes overlap by more than a touch.
    pub fn overlaps(&self, other: &Aabb) -> bool {
        !self.intersection(other).is_empty()
    }

    pub fn contains(&self, p: Vec3) -> bool {
        p.cmpge(self.min).all() && p.cmple(self.max).all()
    }

    /// The footprints (seen from above) overlap.
    pub fn overlaps_xz(&self, other: &Aabb) -> bool {
        self.min.x < other.max.x
            && other.min.x < self.max.x
            && self.min.z < other.max.z
            && other.min.z < self.max.z
    }

    /// This box with `hole` taken out: up to six boxes.
    pub fn subtract(&self, hole: &Aabb) -> Vec<Aabb> {
        let cut = self.intersection(hole);
        if cut.is_empty() {
            return vec![*self];
        }
        let mut out = Vec::new();
        let mut rest = *self;
        // Slice off what lies outside the hole along each axis in turn.
        for axis in 0..3 {
            if rest.min[axis] < cut.min[axis] {
                let mut piece = rest;
                piece.max[axis] = cut.min[axis];
                out.push(piece);
                rest.min[axis] = cut.min[axis];
            }
            if rest.max[axis] > cut.max[axis] {
                let mut piece = rest;
                piece.min[axis] = cut.max[axis];
                out.push(piece);
                rest.max[axis] = cut.max[axis];
            }
        }
        // Heights such as -6 + 5.6 and -0.4 are not quite the same number, and
        // the sheet left between them would be solid, but not to be seen.
        out.retain(|b| b.size().min_element() > THINNEST);
        out
    }

    /// Where a ray first enters the box, as a distance along `dir`.
    pub fn ray(&self, origin: Vec3, dir: Vec3) -> Option<f32> {
        let inv = dir.recip();
        let t1 = (self.min - origin) * inv;
        let t2 = (self.max - origin) * inv;
        let tmin = t1.min(t2).max_element();
        let tmax = t1.max(t2).min_element();
        (tmax >= tmin.max(0.0)).then_some(tmin.max(0.0))
    }
}

/// The form of a shape.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Box(Aabb),
    /// A box whose top slopes from its bottom at one end up to its full
    /// height at the end `up` points to.
    Wedge {
        b: Aabb,
        up: Dir,
    },
    /// An upright cylinder: bottom centre, radius, height.
    Cylinder {
        base: Vec3,
        radius: f32,
        h: f32,
    },
    /// Flat faces around any corners, without dents.
    Hull(Arc<Hull>),
}

impl Shape {
    pub fn bounds(&self) -> Aabb {
        match *self {
            Shape::Box(b) | Shape::Wedge { b, .. } => b,
            Shape::Cylinder { base, radius, h } => Aabb::new(
                base - Vec3::new(radius, 0.0, radius),
                base + Vec3::new(radius, h, radius),
            ),
            Shape::Hull(ref h) => h.bounds,
        }
    }

    /// The top's height above the ground point (x, z), if the shape covers
    /// it.
    pub fn top_at(&self, x: f32, z: f32) -> Option<f32> {
        match *self {
            Shape::Box(b) => {
                (x >= b.min.x && x <= b.max.x && z >= b.min.z && z <= b.max.z).then_some(b.max.y)
            }
            Shape::Wedge { b, up } => {
                if !(x >= b.min.x && x <= b.max.x && z >= b.min.z && z <= b.max.z) {
                    return None;
                }
                Some(b.min.y + wedge_rise(&b, up, x, z) * (b.max.y - b.min.y))
            }
            Shape::Cylinder { base, radius, h } => {
                (Vec2::new(x - base.x, z - base.z).length() <= radius).then_some(base.y + h)
            }
            Shape::Hull(ref h) => h.column(x, z).map(|c| c.top),
        }
    }

    /// What the shape takes up over the square around (x, z) of half-size
    /// `half`, if it covers part of it.
    pub fn cover(&self, x: f32, z: f32, half: f32) -> Option<Cover> {
        if let Shape::Hull(h) = self {
            return h.cover(x, z, half);
        }
        self.top_over(x, z, half).map(|top| Cover {
            bottom: self.bounds().min.y,
            top,
            slope: self.slope(),
        })
    }

    /// The top's height anywhere over the square around (x, z) of half-size
    /// `half`, if the shape covers part of it: the highest point of the
    /// shape's top inside the square.
    fn top_over(&self, x: f32, z: f32, half: f32) -> Option<f32> {
        let sq = Aabb::new(
            Vec3::new(x - half, f32::MIN, z - half),
            Vec3::new(x + half, f32::MAX, z + half),
        );
        match *self {
            Shape::Box(b) => b.overlaps_xz(&sq).then_some(b.max.y),
            Shape::Wedge { b, up } => {
                if !b.overlaps_xz(&sq) {
                    return None;
                }
                let cx = x.clamp(b.min.x, b.max.x);
                let cz = z.clamp(b.min.z, b.max.z);
                Some(b.min.y + wedge_rise(&b, up, cx, cz) * (b.max.y - b.min.y))
            }
            Shape::Cylinder { base, radius, h } => {
                let dx = (base.x - x).abs() - half;
                let dz = (base.z - z).abs() - half;
                let d = Vec2::new(dx.max(0.0), dz.max(0.0)).length();
                (d < radius).then_some(base.y + h)
            }
            Shape::Hull(ref h) => h.cover(x, z, half).map(|c| c.top),
        }
    }

    /// The slope of a wedge's top in degrees (0 for flat tops).
    fn slope(&self) -> f32 {
        match *self {
            Shape::Wedge { b, up } => {
                let s = b.size();
                let run = if up.along_z() { s.z } else { s.x };
                s.y.atan2(run).to_degrees()
            }
            _ => 0.0,
        }
    }

    /// The point is inside the shape.
    pub fn contains(&self, p: Vec3) -> bool {
        let b = self.bounds();
        if !b.contains(p) {
            return false;
        }
        if let Shape::Hull(h) = self {
            return h.contains(p);
        }
        match self.top_at(p.x, p.z) {
            Some(top) => p.y <= top,
            None => false,
        }
    }

    /// Adds the shape's triangles (flat faces, outward normals) to `mesh`.
    pub fn mesh(&self, mesh: &mut Mesh) {
        match *self {
            Shape::Box(b) => {
                let [x0, y0, z0] = b.min.to_array();
                let [x1, y1, z1] = b.max.to_array();
                let p = |x, y, z| Vec3::new(x, y, z);
                // Each face counter-clockwise seen from outside.
                mesh.quad([p(x0, y0, z1), p(x1, y0, z1), p(x1, y1, z1), p(x0, y1, z1)]); // +z
                mesh.quad([p(x1, y0, z0), p(x0, y0, z0), p(x0, y1, z0), p(x1, y1, z0)]); // -z
                mesh.quad([p(x1, y0, z1), p(x1, y0, z0), p(x1, y1, z0), p(x1, y1, z1)]); // +x
                mesh.quad([p(x0, y0, z0), p(x0, y0, z1), p(x0, y1, z1), p(x0, y1, z0)]); // -x
                mesh.quad([p(x0, y1, z1), p(x1, y1, z1), p(x1, y1, z0), p(x0, y1, z0)]); // +y
                mesh.quad([p(x0, y0, z0), p(x1, y0, z0), p(x1, y0, z1), p(x0, y0, z1)]); // -y
            }
            Shape::Wedge { b, up } => {
                let c = wedge_corners(&b, up);
                // c: bottom corners [low-left, low-right, high-right, high-left]
                // seen from above going counter-clockwise, and the two top
                // corners over the high end.
                let [l0, l1, h1, h0] = c.bottom;
                let [t1, t0] = c.top;
                mesh.quad([l0, h0, h1, l1]); // bottom (faces down)
                mesh.quad([h1, h0, t0, t1]); // high end
                mesh.quad([l0, l1, t1, t0]); // slope
                mesh.tri([l1, h1, t1]); // side
                mesh.tri([h0, l0, t0]); // other side
            }
            Shape::Cylinder { base, radius, h } => {
                const N: usize = 16;
                let ring = |i: usize, y: f32| {
                    let a = i as f32 / N as f32 * std::f32::consts::TAU;
                    base + Vec3::new(a.cos() * radius, y, -a.sin() * radius)
                };
                for i in 0..N {
                    let (a0, a1) = (ring(i, 0.0), ring(i + 1, 0.0));
                    let (b0, b1) = (ring(i, h), ring(i + 1, h));
                    let mid = (a0 + a1) / 2.0 - base;
                    let n = Vec3::new(mid.x, 0.0, mid.z).normalize();
                    mesh.quad_with_normal([a0, a1, b1, b0], n);
                    mesh.tri([base + Vec3::Y * h, b0, b1]);
                    mesh.tri([base, a1, a0]);
                }
            }
            Shape::Hull(ref h) => h.mesh(mesh),
        }
    }

    /// The shape's outline edges, for drawing lines over the faces.
    pub fn edges(&self) -> Vec<[Vec3; 2]> {
        match *self {
            Shape::Box(b) => {
                let c = |i: u32| {
                    Vec3::new(
                        if i & 1 == 0 { b.min.x } else { b.max.x },
                        if i & 2 == 0 { b.min.y } else { b.max.y },
                        if i & 4 == 0 { b.min.z } else { b.max.z },
                    )
                };
                let mut out = Vec::new();
                for i in 0..8u32 {
                    for bit in [1, 2, 4] {
                        if i & bit == 0 {
                            out.push([c(i), c(i | bit)]);
                        }
                    }
                }
                out
            }
            Shape::Wedge { b, up } => {
                let c = wedge_corners(&b, up);
                let [l0, l1, h1, h0] = c.bottom;
                let [t1, t0] = c.top;
                vec![
                    [l0, l1],
                    [l1, h1],
                    [h1, h0],
                    [h0, l0],
                    [h0, t0],
                    [h1, t1],
                    [t0, t1],
                    [l0, t0],
                    [l1, t1],
                ]
            }
            Shape::Cylinder { base, radius, h } => {
                const N: usize = 16;
                let ring = |i: usize, y: f32| {
                    let a = i as f32 / N as f32 * std::f32::consts::TAU;
                    base + Vec3::new(a.cos() * radius, y, -a.sin() * radius)
                };
                let mut out = Vec::new();
                for i in 0..N {
                    out.push([ring(i, 0.0), ring(i + 1, 0.0)]);
                    out.push([ring(i, h), ring(i + 1, h)]);
                }
                for i in [0, N / 4, N / 2, 3 * N / 4] {
                    out.push([ring(i, 0.0), ring(i, h)]);
                }
                out
            }
            Shape::Hull(ref h) => h.edges.clone(),
        }
    }
}

/// How far up the slope (0 at the low end, 1 at the high end) the point is.
fn wedge_rise(b: &Aabb, up: Dir, x: f32, z: f32) -> f32 {
    let t = match up {
        Dir::North => (b.max.z - z) / (b.max.z - b.min.z),
        Dir::South => (z - b.min.z) / (b.max.z - b.min.z),
        Dir::East => (x - b.min.x) / (b.max.x - b.min.x),
        Dir::West => (b.max.x - x) / (b.max.x - b.min.x),
    };
    t.clamp(0.0, 1.0)
}

struct WedgeCorners {
    /// Ground corners: low end (two), then high end (two), going around.
    bottom: [Vec3; 4],
    /// Top corners over the high end: over bottom[2], over bottom[3].
    top: [Vec3; 2],
}

fn wedge_corners(b: &Aabb, up: Dir) -> WedgeCorners {
    let y0 = b.min.y;
    let y1 = b.max.y;
    let (x0, x1, z0, z1) = (b.min.x, b.max.x, b.min.z, b.max.z);
    let p = |x, z| Vec3::new(x, y0, z);
    // Corners listed counter-clockwise seen from above (x right, z down on
    // screen is clockwise; in world terms with +y up these keep the faces
    // pointing out).
    let bottom = match up {
        // Low end south (z1), high end north (z0).
        Dir::North => [p(x0, z1), p(x1, z1), p(x1, z0), p(x0, z0)],
        Dir::South => [p(x1, z0), p(x0, z0), p(x0, z1), p(x1, z1)],
        Dir::East => [p(x0, z0), p(x0, z1), p(x1, z1), p(x1, z0)],
        Dir::West => [p(x1, z1), p(x1, z0), p(x0, z0), p(x0, z1)],
    };
    let top = [
        bottom[2] + Vec3::Y * (y1 - y0),
        bottom[3] + Vec3::Y * (y1 - y0),
    ];
    WedgeCorners { bottom, top }
}

/// Triangles with flat normals.
#[derive(Debug, Clone, Default)]
pub struct Mesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
}

impl Mesh {
    pub fn tri(&mut self, p: [Vec3; 3]) {
        let n = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
        let base = self.positions.len() as u32;
        for v in p {
            self.positions.push(v.to_array());
            self.normals.push(n.to_array());
        }
        self.indices.extend([base, base + 1, base + 2]);
    }

    /// A quad given counter-clockwise seen from outside.
    pub fn quad(&mut self, p: [Vec3; 4]) {
        let n = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
        self.quad_with_normal(p, n);
    }

    /// A flat polygon without dents, counter-clockwise seen from outside.
    pub fn polygon(&mut self, corners: &[Vec3], n: Vec3) {
        let base = self.positions.len() as u32;
        for v in corners {
            self.positions.push(v.to_array());
            self.normals.push(n.to_array());
        }
        for i in 1..corners.len().max(1) as u32 - 1 {
            self.indices.extend([base, base + i, base + i + 1]);
        }
    }

    pub fn quad_with_normal(&mut self, p: [Vec3; 4], n: Vec3) {
        let base = self.positions.len() as u32;
        for v in p {
            self.positions.push(v.to_array());
            self.normals.push(n.to_array());
        }
        self.indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

/// Which part of its piece a shape is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Floor,
    Wall(Dir),
    Ceiling,
    /// The whole piece (blocks, ramps, pillars).
    Body,
    /// Step number n of a flight of stairs.
    Step(u32),
    /// A platform that moves; the shape is where it starts.
    Lift,
}

/// A shape made from a piece.
#[derive(Debug, Clone, PartialEq)]
pub struct Solid {
    /// Index of the piece in [`Level::pieces`].
    pub piece: usize,
    pub part: Part,
    pub role: Role,
    pub shape: Shape,
}

/// Every shape of a level.
#[derive(Debug, Clone, Default)]
pub struct Built {
    pub solids: Vec<Solid>,
    /// Around every shape and marker. Empty for an empty level.
    pub bounds: Option<Aabb>,
    /// The pieces that are nothing but light, such as beams.
    pub light: BTreeSet<usize>,
}

impl Built {
    /// The first shape a ray hits, and the distance to it. Leaves out those
    /// `seen` says no to.
    pub fn ray(
        &self,
        origin: Vec3,
        dir: Vec3,
        seen: impl Fn(&Solid) -> bool,
    ) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32)> = None;
        for (i, s) in self.solids.iter().enumerate() {
            if seen(s)
                && let Some(t) = ray_shape(&s.shape, origin, dir)
                && best.is_none_or(|(_, bt)| t < bt)
            {
                best = Some((i, t));
            }
        }
        best
    }
}

/// Where a ray hits a shape. Boxes and free-form solids exactly; wedges and cylinders by
/// marching inside their bounds, close enough for picking.
pub fn ray_shape(shape: &Shape, origin: Vec3, dir: Vec3) -> Option<f32> {
    let b = shape.bounds();
    let enter = b.ray(origin, dir)?;
    match shape {
        Shape::Box(_) => Some(enter),
        Shape::Hull(h) => h.ray(origin, dir),
        _ => {
            let exit = {
                // Distance to leave the box: march at most its diagonal.
                enter + b.size().length() + 0.01
            };
            let mut t = enter;
            let step = 0.02;
            while t <= exit {
                if shape.contains(origin + dir * t) {
                    return Some(t);
                }
                t += step;
            }
            None
        }
    }
}

/// Builds every shape of the level.
pub fn build(level: &Level) -> Built {
    let mut solids = Vec::new();

    // Rooms first. Each room's shapes lose what earlier rooms already
    // cover, so a wall two rooms share is built once.
    // Ceilings come last: where one is also the floor of a room above, it is
    // that floor, which the player can stand on.
    let boxes = |ceilings: bool| {
        level
            .pieces
            .iter()
            .enumerate()
            .filter_map(|(i, p)| match p {
                Piece::Room(room) => Some((i, room)),
                _ => None,
            })
            .flat_map(|(i, room)| room_boxes(room).into_iter().map(move |(p, b)| (i, p, b)))
            .filter(move |(_, part, _)| (*part == Part::Ceiling) == ceilings)
    };
    let mut room_solids: Vec<Solid> = Vec::new();
    for (i, part, b) in boxes(false).chain(boxes(true)) {
        let mut parts = vec![b];
        for earlier in &room_solids {
            let Shape::Box(e) = earlier.shape else {
                continue;
            };
            parts = parts.iter().flat_map(|p| p.subtract(&e)).collect();
        }
        let role = match part {
            Part::Floor => Role::Floor,
            _ => Role::Wall,
        };
        for p in parts {
            room_solids.push(Solid {
                piece: i,
                part,
                role,
                shape: Shape::Box(p),
            });
        }
    }

    // Openings and cuts take holes out of every room's shapes.
    let mut holes = Vec::new();
    for piece in &level.pieces {
        match piece {
            Piece::Opening(o) => {
                if let Some(room) = level.room(&o.room) {
                    holes.push(opening_box(room, o));
                }
            }
            Piece::Cut(c) => holes.push(Aabb::footprint(c.x, c.y, c.z, c.w, c.h, c.d)),
            _ => {}
        }
    }
    for s in room_solids {
        let Shape::Box(b) = s.shape else { continue };
        let mut parts = vec![b];
        for hole in &holes {
            parts = parts.iter().flat_map(|p| p.subtract(hole)).collect();
        }
        for p in parts {
            solids.push(Solid {
                shape: Shape::Box(p),
                ..s
            });
        }
    }

    for (i, piece) in level.pieces.iter().enumerate() {
        match piece {
            Piece::Block(p) => solids.push(Solid {
                piece: i,
                part: Part::Body,
                role: p.role,
                shape: Shape::Box(Aabb::footprint(p.x, p.y, p.z, p.w, p.h, p.d)),
            }),
            Piece::Ramp(p) => solids.push(Solid {
                piece: i,
                part: Part::Body,
                role: p.role,
                shape: Shape::Wedge {
                    b: Aabb::footprint(p.x, p.y, p.z, p.w, p.h, p.d),
                    up: p.up,
                },
            }),
            Piece::Stairs(p) => {
                let b = Aabb::footprint(p.x, p.y, p.z, p.w, p.h, p.d);
                let n = p.step_count();
                for k in 0..n {
                    let f0 = k as f32 / n as f32;
                    let top = b.min.y + (k + 1) as f32 / n as f32 * p.h;
                    let mut s = b;
                    s.max.y = top;
                    // Step k covers the run from f0 to the high end, so the
                    // stairs are solid underneath.
                    match p.up {
                        Dir::North => s.max.z = b.max.z - f0 * p.d,
                        Dir::South => s.min.z = b.min.z + f0 * p.d,
                        Dir::East => s.min.x = b.min.x + f0 * p.w,
                        Dir::West => s.max.x = b.max.x - f0 * p.w,
                    }
                    // Only the part of the step not under the next one.
                    let f1 = (k + 1) as f32 / n as f32;
                    if k + 1 < n {
                        match p.up {
                            Dir::North => s.min.z = b.max.z - f1 * p.d,
                            Dir::South => s.max.z = b.min.z + f1 * p.d,
                            Dir::East => s.max.x = b.min.x + f1 * p.w,
                            Dir::West => s.min.x = b.max.x - f1 * p.w,
                        }
                    }
                    solids.push(Solid {
                        piece: i,
                        part: Part::Step(k),
                        role: p.role,
                        shape: Shape::Box(s),
                    });
                }
            }
            Piece::Brush(p) => {
                if let Some(hull) = Hull::new(&p.corners()) {
                    solids.push(Solid {
                        piece: i,
                        part: Part::Body,
                        role: p.role,
                        shape: Shape::Hull(Arc::new(hull)),
                    });
                }
            }
            Piece::Curve(p) => solids.extend(curve_hulls(p).into_iter().map(|h| Solid {
                piece: i,
                part: Part::Body,
                role: p.role,
                shape: Shape::Hull(Arc::new(h)),
            })),
            Piece::Lift(p) => solids.push(Solid {
                piece: i,
                part: Part::Lift,
                role: Role::Floor,
                shape: Shape::Box(Aabb::footprint(p.x, p.y, p.z, p.w, p.h, p.d)),
            }),
            Piece::Pillar(p) => solids.push(Solid {
                piece: i,
                part: Part::Body,
                role: p.role,
                shape: Shape::Cylinder {
                    base: Vec3::new(p.x, p.y, p.z),
                    radius: p.radius,
                    h: p.h,
                },
            }),
            _ => {}
        }
    }

    let mut bounds: Option<Aabb> = None;
    let mut grow = |b: Aabb| bounds = Some(bounds.map_or(b, |a| a.union(&b)));
    for s in &solids {
        grow(s.shape.bounds());
    }
    for p in &level.pieces {
        if let Piece::Marker(m) = p {
            grow(Aabb::footprint(
                m.x,
                m.y,
                m.z,
                0.5,
                level.player.height,
                0.5,
            ));
        } else if let Piece::Lamp(l) = p {
            grow(Aabb::footprint(l.x, l.y, l.z, 0.3, 0.3, 0.3));
        } else if let Piece::Note(n) = p {
            grow(Aabb::footprint(n.x, n.y, n.z, 0.3, 0.3, 0.3));
        } else if matches!(p, Piece::JumpPad(_) | Piece::Teleporter(_))
            && let Some(b) = piece_bounds(level, p)
        {
            grow(b);
        }
    }
    let names = by_name(level);
    let light = level
        .pieces
        .iter()
        .enumerate()
        .filter(|(_, p)| only_light(level, &names, p))
        .map(|(i, _)| i)
        .collect();
    Built {
        solids,
        bounds,
        light,
    }
}

/// A room's floor, walls and ceiling before shared walls and openings are
/// taken out.
fn room_boxes(r: &Room) -> Vec<(Part, Aabb)> {
    let t = if r.walls { r.wall } else { 0.0 };
    let (x0, x1) = (r.x - r.w / 2.0, r.x + r.w / 2.0);
    let (z0, z1) = (r.z - r.d / 2.0, r.z + r.d / 2.0);
    let (y0, y1) = (r.y, r.y + r.h);
    let h = t / 2.0;
    let mut out = Vec::new();
    if r.floor {
        out.push((
            Part::Floor,
            Aabb::new(
                Vec3::new(x0 - h, y0 - SLAB, z0 - h),
                Vec3::new(x1 + h, y0, z1 + h),
            ),
        ));
    }
    if r.walls {
        // North and south walls run the full width, corners included; east
        // and west walls fit between them.
        out.push((
            Part::Wall(Dir::North),
            Aabb::new(Vec3::new(x0 - h, y0, z0 - h), Vec3::new(x1 + h, y1, z0 + h)),
        ));
        out.push((
            Part::Wall(Dir::South),
            Aabb::new(Vec3::new(x0 - h, y0, z1 - h), Vec3::new(x1 + h, y1, z1 + h)),
        ));
        out.push((
            Part::Wall(Dir::West),
            Aabb::new(Vec3::new(x0 - h, y0, z0 + h), Vec3::new(x0 + h, y1, z1 - h)),
        ));
        out.push((
            Part::Wall(Dir::East),
            Aabb::new(Vec3::new(x1 - h, y0, z0 + h), Vec3::new(x1 + h, y1, z1 - h)),
        ));
    }
    if r.ceiling {
        out.push((
            Part::Ceiling,
            Aabb::new(
                Vec3::new(x0 - h, y1, z0 - h),
                Vec3::new(x1 + h, y1 + SLAB, z1 + h),
            ),
        ));
    }
    out
}

/// The box an opening takes out of its wall (and of a wall shared with
/// another room).
pub fn opening_box(room: &Room, o: &crate::level::Opening) -> Aabb {
    let t = room.wall.max(0.05) + 0.1;
    let y0 = room.y + o.sill;
    let y1 = y0 + o.height;
    let (cx, cz, w, d) = match o.side {
        Dir::North => (room.x + o.offset, room.z - room.d / 2.0, o.width, t),
        Dir::South => (room.x + o.offset, room.z + room.d / 2.0, o.width, t),
        Dir::West => (room.x - room.w / 2.0, room.z + o.offset, t, o.width),
        Dir::East => (room.x + room.w / 2.0, room.z + o.offset, t, o.width),
    };
    Aabb::new(
        Vec3::new(cx - w / 2.0, y0, cz - d / 2.0),
        Vec3::new(cx + w / 2.0, y1, cz + d / 2.0),
    )
}

/// A piece that carries the player, for drawing.
pub struct Ride {
    /// Where the player gets on.
    pub from: Aabb,
    /// The way from there to the other end.
    pub way: Vec<Vec3>,
    /// Where the piece's other end is, which can be dragged.
    pub to: Vec3,
    /// As sRGB.
    pub color: [f32; 3],
}

/// What to draw for a jump pad, a teleporter or a lift.
pub fn ride(level: &Level, piece: &Piece) -> Option<Ride> {
    let from = match piece {
        Piece::JumpPad(_) | Piece::Teleporter(_) | Piece::Lift(_) => piece_bounds(level, piece)?,
        _ => return None,
    };
    let (way, to, color) = match piece {
        Piece::JumpPad(p) => (
            p.arc(level.player.gravity),
            Vec3::new(p.to_x, p.to_y, p.to_z),
            [0.10, 0.85, 0.75],
        ),
        Piece::Teleporter(p) => {
            let to = Vec3::new(p.to_x, p.to_y, p.to_z);
            (
                vec![from.center(), to + Vec3::Y * 0.9],
                to,
                [0.75, 0.40, 0.95],
            )
        }
        Piece::Lift(p) => {
            let to = Vec3::new(p.to_x, p.to_y, p.to_z);
            let top = Vec3::Y * p.h;
            let at = Vec3::new(p.x, p.y, p.z);
            (vec![at + top, to + top], to, [0.95, 0.75, 0.20])
        }
        _ => return None,
    };
    Some(Ride {
        from,
        way,
        to,
        color,
    })
}

fn around(points: &[Vec3]) -> Option<Aabb> {
    Some(Aabb {
        min: points.iter().copied().reduce(Vec3::min)?,
        max: points.iter().copied().reduce(Vec3::max)?,
    })
}

/// The box a piece takes up, for selection outlines and picking. Openings
/// give their hole; markers and notes a small box around them.
pub fn piece_bounds(level: &Level, piece: &Piece) -> Option<Aabb> {
    Some(match piece {
        Piece::Room(r) => {
            let t = if r.walls { r.wall / 2.0 } else { 0.0 };
            let top = if r.walls || r.ceiling { r.h } else { 0.0 };
            Aabb::new(
                Vec3::new(r.x - r.w / 2.0 - t, r.y - SLAB, r.z - r.d / 2.0 - t),
                Vec3::new(r.x + r.w / 2.0 + t, r.y + top, r.z + r.d / 2.0 + t),
            )
        }
        Piece::Block(p) => Aabb::footprint(p.x, p.y, p.z, p.w, p.h, p.d),
        Piece::Ramp(p) => Aabb::footprint(p.x, p.y, p.z, p.w, p.h, p.d),
        Piece::Stairs(p) => Aabb::footprint(p.x, p.y, p.z, p.w, p.h, p.d),
        Piece::Pillar(p) => Aabb::footprint(p.x, p.y, p.z, p.radius * 2.0, p.h, p.radius * 2.0),
        Piece::Cut(p) => Aabb::footprint(p.x, p.y, p.z, p.w, p.h, p.d),
        Piece::Lift(p) => Aabb::footprint(p.x, p.y, p.z, p.w, p.h, p.d),
        Piece::JumpPad(p) => Aabb::footprint(p.x, p.y, p.z, p.w, p.h, p.d),
        Piece::Teleporter(p) => Aabb::footprint(p.x, p.y, p.z, p.w, p.h, p.d),
        Piece::Brush(p) => around(&p.corners())?,
        // The points a curve is pulled toward are beyond it.
        Piece::Curve(p) => curve_hulls(p)
            .iter()
            .map(|h| h.bounds)
            .reduce(|a, b| a.union(&b))?,
        Piece::Opening(o) => opening_box(level.room(&o.room)?, o),
        Piece::Marker(m) => Aabb::footprint(m.x, m.y, m.z, 0.6, level.player.height, 0.6),
        // Lamps hang: their place is their middle.
        Piece::Lamp(l) => Aabb::footprint(l.x, l.y - 0.2, l.z, 0.4, 0.4, 0.4),
        Piece::Note(n) => Aabb::footprint(n.x, n.y, n.z, 0.4, 0.4, 0.4),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::{Opening, Preset, Ramp};

    fn room(name: &str, x: f32, z: f32) -> Piece {
        Piece::Room(Room {
            name: name.into(),
            x,
            z,
            w: 8.0,
            d: 8.0,
            ..Room::default()
        })
    }

    fn volume(built: &Built) -> f32 {
        built.solids.iter().map(|s| s.shape.bounds().volume()).sum()
    }

    #[test]
    fn subtracting_a_hole_keeps_the_rest_of_the_volume() {
        let b = Aabb::new(Vec3::ZERO, Vec3::splat(4.0));
        let hole = Aabb::new(Vec3::splat(1.0), Vec3::splat(2.0));
        let parts = b.subtract(&hole);
        let v: f32 = parts.iter().map(|p| p.volume()).sum();
        assert!((v - (64.0 - 1.0)).abs() < 1e-4);
        assert!(parts.iter().all(|p| !p.overlaps(&hole)));
    }

    #[test]
    fn two_rooms_side_by_side_share_one_wall() {
        let mut level = crate::level::Level::new("t", Preset::Fps);
        level.pieces.push(room("a", 0.0, 0.0));
        let one = volume(&build(&level));
        level.pieces.push(room("b", 8.0, 0.0));
        let two = volume(&build(&level));
        // The second room adds less than the first: the shared wall (and
        // the floor under it) is not built twice.
        assert!(two < 2.0 * one - 0.5, "{one} {two}");
        // No two shapes overlap.
        let built = build(&level);
        for (i, a) in built.solids.iter().enumerate() {
            for b in &built.solids[i + 1..] {
                assert!(
                    !a.shape.bounds().overlaps(&b.shape.bounds()),
                    "{a:?} overlaps {b:?}"
                );
            }
        }
    }

    #[test]
    fn a_door_cuts_the_shared_wall() {
        let mut level = crate::level::Level::new("t", Preset::Fps);
        level.pieces.push(room("a", 0.0, 0.0));
        level.pieces.push(room("b", 8.0, 0.0));
        level.pieces.push(Piece::Opening(Opening {
            name: "door".into(),
            room: "b".into(),
            side: Dir::West,
            ..Opening::default()
        }));
        let built = build(&level);
        // A point in the middle of the door is free.
        let p = Vec3::new(4.0, 1.0, 0.0);
        assert!(built.solids.iter().all(|s| !s.shape.contains(p)));
        // A point in the wall beside it is not.
        let q = Vec3::new(4.0, 1.0, 2.5);
        assert!(built.solids.iter().any(|s| s.shape.contains(q)));
    }

    #[test]
    fn a_ramp_top_rises_toward_up() {
        let r = Ramp {
            w: 2.0,
            d: 4.0,
            h: 1.0,
            up: Dir::North,
            ..Ramp::default()
        };
        let shape = Shape::Wedge {
            b: Aabb::footprint(r.x, r.y, r.z, r.w, r.h, r.d),
            up: r.up,
        };
        let south = shape.top_at(0.0, 1.9).unwrap();
        let north = shape.top_at(0.0, -1.9).unwrap();
        assert!(north > south);
        assert!((shape.slope() - (1.0f32).atan2(4.0).to_degrees()).abs() < 1e-3);
    }

    #[test]
    fn stairs_climb_in_even_steps() {
        let mut level = crate::level::Level::new("t", Preset::Fps);
        level.pieces.push(Piece::Stairs(crate::level::Stairs {
            name: "s".into(),
            h: 1.0,
            d: 5.0,
            up: Dir::North,
            ..Default::default()
        }));
        let built = build(&level);
        assert_eq!(built.solids.len(), 5);
        let tops: Vec<f32> = built
            .solids
            .iter()
            .map(|s| s.shape.bounds().max.y)
            .collect();
        for w in tops.windows(2) {
            assert!((w[1] - w[0] - 0.2).abs() < 1e-4);
        }
    }

    #[test]
    fn shape_meshes_have_outward_normals() {
        let shapes = [
            Shape::Box(Aabb::new(Vec3::ZERO, Vec3::ONE)),
            Shape::Wedge {
                b: Aabb::new(Vec3::ZERO, Vec3::ONE),
                up: Dir::North,
            },
            Shape::Wedge {
                b: Aabb::new(Vec3::ZERO, Vec3::ONE),
                up: Dir::East,
            },
            Shape::Cylinder {
                base: Vec3::ZERO,
                radius: 1.0,
                h: 1.0,
            },
        ];
        for shape in shapes {
            let mut mesh = Mesh::default();
            shape.mesh(&mut mesh);
            let center = shape.bounds().center();
            for tri in mesh.indices.chunks(3) {
                let p: Vec<Vec3> = tri
                    .iter()
                    .map(|&i| Vec3::from(mesh.positions[i as usize]))
                    .collect();
                let n = (p[1] - p[0]).cross(p[2] - p[0]);
                let mid = (p[0] + p[1] + p[2]) / 3.0;
                assert!(n.dot(mid - center) > -1e-4, "{shape:?} has an inward face");
            }
        }
    }
}

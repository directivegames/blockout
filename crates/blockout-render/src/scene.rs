//! Turns a level into vertices on the CPU: lit faces, see-through faces,
//! flat overlays and lines. The renderer uploads them as they are.

use std::collections::{BTreeMap, HashSet};

use blockout_core::check::strips;
use blockout_core::geom::{Aabb, Mesh, Part, Shape, piece_bounds, ride};
use blockout_core::hull::curve_sheet;
use blockout_core::level::{MarkerType, Piece, Role};
use blockout_core::light::{Baked, Faces, Lights};
use blockout_core::material::{by_name, dress};
use glam::Vec3;

use crate::{Line, SceneInput};

/// One vertex, as the shader reads it.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    /// Linear colour and opacity.
    pub color: [f32; 4],
    /// 1: draw the grid on it.
    pub grid: f32,
    /// Roughness, metalness and glow, for the realistic light.
    pub material: [f32; 3],
    /// Where it is on the picture of its material, if it has one.
    pub uv: [f32; 2],
    /// The light of lamps, and how much of the sky it sees.
    pub light: [f32; 4],
    /// Where that is in the picture of the light instead, from 0 on.
    pub spot: [f32; 2],
}

/// No lamps, under the open sky.
pub const OPEN: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
/// Not in the picture of the light.
const NOWHERE: [f32; 2] = [-1.0; 2];

pub const VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
    0 => Float32x3,
    1 => Float32x3,
    2 => Float32x4,
    3 => Float32,
    4 => Float32x3,
    5 => Float32x2,
    6 => Float32x4,
    7 => Float32x2,
];

/// A plain, dull surface.
pub const MATTE: [f32; 3] = [0.8, 0.0, 0.0];

/// How a role's surface takes the light: roughness, metalness and glow.
fn material(role: Role, part: Part) -> [f32; 3] {
    match (role, part) {
        (_, Part::Wall(_) | Part::Ceiling) => [0.88, 0.0, 0.0],
        (Role::Floor, _) => [0.55, 0.0, 0.0],
        (Role::Cover, _) => [0.5, 0.0, 0.0],
        (Role::Climb, _) => [0.42, 0.35, 0.0],
        (Role::Danger, _) => [0.6, 0.0, 0.9],
        (Role::Deco, _) => [0.35, 0.0, 0.0],
        (Role::Water, _) => [0.08, 0.0, 0.0],
        _ => [0.7, 0.0, 0.0],
    }
}

/// Triangles: vertices and indices.
#[derive(Debug, Default, Clone)]
pub struct Tris {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

impl Tris {
    fn add_mesh(&mut self, mesh: &Mesh, color: [f32; 4], grid: f32, material: [f32; 3]) {
        let base = self.vertices.len() as u32;
        for (p, n) in mesh.positions.iter().zip(&mesh.normals) {
            self.vertices.push(Vertex {
                pos: *p,
                normal: *n,
                color,
                grid,
                material,
                uv: [0.0; 2],
                light: OPEN,
                spot: NOWHERE,
            });
        }
        self.indices.extend(mesh.indices.iter().map(|i| base + i));
    }

    /// Faces with a picture. `tint` goes over it.
    fn add_picture(&mut self, mesh: &Mesh, uv: &[[f32; 2]], tint: [f32; 4]) {
        let from = self.vertices.len();
        self.add_mesh(mesh, tint, 0.0, MATTE);
        for (v, uv) in self.vertices[from..].iter_mut().zip(uv) {
            v.uv = *uv;
        }
    }

    fn add_shape(&mut self, shape: &Shape, color: [f32; 4], grid: f32) {
        self.add_surface(shape, color, grid, MATTE);
    }

    fn add_surface(&mut self, shape: &Shape, color: [f32; 4], grid: f32, material: [f32; 3]) {
        let mut mesh = Mesh::default();
        shape.mesh(&mut mesh);
        self.add_mesh(&mesh, color, grid, material);
    }

    pub fn append(&mut self, other: Tris) {
        let base = self.vertices.len() as u32;
        self.vertices.extend(other.vertices);
        self.indices.extend(other.indices.iter().map(|i| base + i));
    }

    /// Puts all of it in the same light.
    pub fn light(&mut self, light: [f32; 4]) {
        for v in &mut self.vertices {
            v.light = light;
        }
    }

    /// A lift where it is now.
    pub fn add_lift(&mut self, b: &Aabb) {
        let m = material(Role::Floor, Part::Lift);
        self.add_surface(&Shape::Box(*b), rgba(LIFT, 1.0), 1.0, m);
    }

    /// A flat quad, corners in order.
    fn quad(&mut self, p: [Vec3; 4], color: [f32; 4]) {
        let n = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
        let base = self.vertices.len() as u32;
        for v in p {
            self.vertices.push(Vertex {
                pos: v.to_array(),
                normal: n.to_array(),
                color,
                grid: 0.0,
                material: MATTE,
                uv: [0.0; 2],
                light: OPEN,
                spot: NOWHERE,
            });
        }
        self.indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

/// Everything to draw, by pass.
#[derive(Debug, Default, Clone)]
pub struct Geometry {
    /// Lit, opaque faces.
    pub solid: Tris,
    /// Lit, see-through faces (blockers, the ground).
    pub glass: Tris,
    /// Faces with a material, by its place in the level's list.
    pub pictures: BTreeMap<usize, Tris>,
    /// Unlit, see-through faces drawn on top (reach tint, ribbons).
    pub overlay: Tris,
    /// Line segments, two vertices each.
    pub lines: Vec<Vertex>,
}

impl Geometry {
    fn line(&mut self, a: Vec3, b: Vec3, color: [f32; 4]) {
        for p in [a, b] {
            self.lines.push(Vertex {
                pos: p.to_array(),
                normal: [0.0; 3],
                color,
                grid: 0.0,
                material: MATTE,
                uv: [0.0; 2],
                light: OPEN,
                spot: NOWHERE,
            });
        }
    }

    fn box_edges(&mut self, b: &Aabb, color: [f32; 4]) {
        for [a, c] in Shape::Box(*b).edges() {
            self.line(a, c, color);
        }
    }

    /// A flat strip `width` wide from `a` to `b`, lying as level as it can.
    fn ribbon(&mut self, a: Vec3, b: Vec3, width: f32, color: [f32; 4]) {
        let d = b - a;
        let mut side = Vec3::new(-d.z, 0.0, d.x).normalize_or_zero();
        if side == Vec3::ZERO {
            // Straight up or down: a strip facing the south.
            side = Vec3::X;
        }
        let s = side * width / 2.0;
        // The overlay pass draws both sides.
        self.overlay.quad([a + s, b + s, b - s, a - s], color);
    }
}

/// Converts an sRGB colour component to linear.
pub fn linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear3(c: [f32; 3]) -> [f32; 3] {
    c.map(linear)
}

fn rgba(c: [f32; 3], a: f32) -> [f32; 4] {
    let [r, g, b] = linear3(c);
    [r, g, b, a]
}

/// The colour of lifts, sRGB.
const LIFT: [f32; 3] = [0.85, 0.74, 0.42];

/// The selection colour, sRGB.
pub const HIGHLIGHT: [f32; 3] = [0.2, 0.55, 1.0];

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

impl Geometry {
    /// The faces that lamps light, always in the same order.
    fn lit(&mut self) -> impl Iterator<Item = &mut Tris> {
        std::iter::once(&mut self.solid).chain(self.pictures.values_mut())
    }

    /// Works out the light on it.
    pub fn bake(&self, lights: &Lights) -> Baked {
        let all: Vec<&Tris> = std::iter::once(&self.solid)
            .chain(self.pictures.values())
            .collect();
        let corners: Vec<_> = all
            .iter()
            .map(|t| {
                let positions: Vec<_> = t.vertices.iter().map(|v| v.pos).collect();
                let normals: Vec<_> = t.vertices.iter().map(|v| v.normal).collect();
                (positions, normals)
            })
            .collect();
        let faces: Vec<Faces> = all
            .iter()
            .zip(&corners)
            .map(|(t, (positions, normals))| Faces {
                positions,
                normals,
                indices: &t.indices,
            })
            .collect();
        lights.bake(&faces)
    }

    /// Puts light on it that was worked out for the same shapes. Gives
    /// false, and does nothing, when it is for others.
    fn put_light(&mut self, light: &Baked) -> bool {
        let sizes = light.corners.iter().map(Vec::len);
        if !self.lit().map(|t| t.vertices.len()).eq(sizes) {
            return false;
        }
        for (t, corners) in self.lit().zip(&light.corners) {
            for (v, c) in t.vertices.iter_mut().zip(corners) {
                (v.light, v.spot) = (c.light, c.spot);
            }
        }
        true
    }
}

/// Builds the geometry for `input`.
pub fn build(input: &SceneInput) -> Geometry {
    let mut g = shapes(input);
    if let Some(light) = input.light {
        g.put_light(light);
    }
    g
}

fn shapes(input: &SceneInput) -> Geometry {
    let mut g = Geometry::default();
    let level = input.level;
    let selected = |piece: usize| input.selected.contains(&piece);
    let edge = [0.05, 0.05, 0.06, 0.55];

    let names = match input.pictures {
        Some(_) => by_name(level),
        None => BTreeMap::new(),
    };
    // Curves with a material are drawn whole, not solid by solid.
    let mut sheets = HashSet::new();

    for s in &input.built.solids {
        if input.hide_ceilings && s.part == Part::Ceiling {
            continue;
        }
        let lift = s.part == Part::Lift;
        if lift && input.hide_lifts {
            continue;
        }
        let mut c = if lift { LIFT } else { s.role.color() };
        if selected(s.piece) {
            c = mix(c, HIGHLIGHT, 0.35);
        }
        // The player does not see what they only bump into. One picked in the
        // list shows even when blockers are hidden.
        let hidden = input.realistic || input.hide_blockers && !selected(s.piece);
        if s.role == Role::Blocker && hidden {
            continue;
        }
        let light = input.built.light.contains(&s.piece);
        let mut plain = |mesh: &Mesh| {
            if s.role.see_through() || light {
                g.glass.add_mesh(mesh, rgba(c, 0.35), 1.0, MATTE);
            } else {
                let m = material(s.role, s.part);
                g.solid.add_mesh(mesh, rgba(c, 1.0), 1.0, m);
            }
        };
        let tint = match selected(s.piece) {
            true => rgba(mix([1.0; 3], HIGHLIGHT, 0.45), 1.0),
            false => [1.0; 4],
        };
        let sheet = match &level.pieces[s.piece] {
            Piece::Curve(c) => names.get(c.material.as_str()).map(|m| (c, *m)),
            _ => None,
        };
        if let Some((c, m)) = sheet {
            if sheets.insert(s.piece) {
                let (mesh, uv) = curve_sheet(c, level.materials[m].size);
                let tris = g.pictures.entry(m).or_default();
                tris.add_picture(&mesh, &uv, tint);
            }
        } else if names.is_empty() {
            let mut mesh = Mesh::default();
            s.shape.mesh(&mut mesh);
            plain(&mesh);
        } else {
            for d in dress(level, &names, s) {
                match d.material {
                    Some(m) => {
                        let tris = g.pictures.entry(m).or_default();
                        tris.add_picture(&d.mesh, &d.uv, tint);
                    }
                    None => plain(&d.mesh),
                }
            }
        }
        // In the realistic light, shading shows the edges.
        if !input.realistic && !light {
            for [a, b] in s.shape.edges() {
                g.line(a, b, edge);
            }
        }
    }

    for piece in &level.pieces {
        let Some(r) = ride(level, piece) else {
            continue;
        };
        let glow = [0.5, 0.0, 0.8];
        match piece {
            Piece::JumpPad(_) => {
                let c = rgba(r.color, 1.0);
                // A plate at its bottom; the box itself is only a place.
                let mut plate = r.from;
                plate.max.y = plate.min.y + 0.06;
                g.solid.add_surface(&Shape::Box(plate), c, 0.0, glow);
            }
            Piece::Teleporter(_) => {
                g.glass
                    .add_shape(&Shape::Box(r.from), rgba(r.color, 0.45), 0.0);
            }
            _ => {}
        }
        if !input.show_markers {
            continue;
        }
        g.box_edges(&r.from, rgba(r.color, 1.0));
        for w in r.way.windows(2) {
            g.ribbon(w[0], w[1], 0.1, rgba(r.color, 0.8));
        }
        match piece {
            Piece::Lift(_) => {
                let by = r.to - r.from.center().with_y(r.from.min.y);
                let end = Aabb::new(r.from.min + by, r.from.max + by);
                g.box_edges(&end, rgba(r.color, 1.0));
            }
            _ => {
                let spot = Aabb::new(r.to - Vec3::splat(0.12), r.to + Vec3::splat(0.12));
                g.solid
                    .add_shape(&Shape::Box(spot), rgba(r.color, 1.0), 0.0);
            }
        }
    }

    if input.show_markers {
        let p = &level.player;
        for piece in &level.pieces {
            match piece {
                Piece::Marker(m) => {
                    let c = rgba(m.marker.color(), 1.0);
                    let base = Vec3::new(m.x, m.y, m.z);
                    let yaw = m.facing.to_radians();
                    let dir = Vec3::new(yaw.sin(), 0.0, -yaw.cos());
                    if m.marker == MarkerType::Camera {
                        let body = Aabb::new(base - Vec3::splat(0.2), base + Vec3::splat(0.2));
                        g.solid.add_shape(&Shape::Box(body), c, 0.0);
                        let pitch = m.pitch.to_radians();
                        let look = dir * pitch.cos() + Vec3::Y * pitch.sin();
                        g.line(base, base + look * 1.2, [c[0], c[1], c[2], 1.0]);
                        continue;
                    }
                    let r = p.radius;
                    let body = Aabb::new(
                        base - Vec3::new(r, 0.0, r),
                        base + Vec3::new(r, p.height, r),
                    );
                    g.solid.add_shape(&Shape::Box(body), c, 0.0);
                    // A nose at eye height shows which way it faces.
                    let nose = base + Vec3::Y * p.eye + dir * (r + 0.12);
                    g.solid.add_shape(
                        &Shape::Box(Aabb::new(
                            nose - Vec3::splat(0.12),
                            nose + Vec3::splat(0.12),
                        )),
                        rgba([0.1, 0.1, 0.12], 1.0),
                        0.0,
                    );
                    let foot = base + Vec3::Y * 0.04;
                    g.ribbon(foot, foot + dir * (r + 0.8), 0.12, c);
                    for [a, b] in Shape::Box(body).edges() {
                        g.line(a, b, edge);
                    }
                }
                Piece::Lamp(l) => {
                    let at = Vec3::new(l.x, l.y, l.z);
                    let c = rgba(l.color, 1.0);
                    // A gem in the colour of its light.
                    let r = 0.16;
                    let around = [Vec3::X, Vec3::NEG_Z, Vec3::NEG_X, Vec3::Z].map(|v| at + v * r);
                    let mut mesh = Mesh::default();
                    for i in 0..4 {
                        let (a, b) = (around[i], around[(i + 1) % 4]);
                        mesh.tri([a, b, at + Vec3::Y * r]);
                        mesh.tri([b, a, at - Vec3::Y * r]);
                        g.line(a, b, edge);
                    }
                    g.solid.add_mesh(&mesh, c, 0.0, [0.8, 0.0, 1.0]);
                    if l.beam > 0.0 {
                        g.line(at, at + l.direction() * 1.2, c);
                    }
                }
                Piece::Note(n) => {
                    let base = Vec3::new(n.x, n.y, n.z);
                    let stick = Aabb::new(
                        base - Vec3::new(0.025, 0.0, 0.025),
                        base + Vec3::new(0.025, 0.8, 0.025),
                    );
                    let yellow = rgba([1.0, 0.86, 0.2], 1.0);
                    g.solid.add_shape(&Shape::Box(stick), yellow, 0.0);
                    let top = base + Vec3::Y * 0.95;
                    g.solid.add_shape(
                        &Shape::Box(Aabb::new(top - Vec3::splat(0.15), top + Vec3::splat(0.15))),
                        yellow,
                        0.0,
                    );
                }
                _ => {}
            }
        }
    }

    // Selection outlines, for every kind of piece (openings and cuts have no
    // shapes of their own).
    for (i, piece) in level.pieces.iter().enumerate() {
        if selected(i)
            && let Some(b) = piece_bounds(level, piece)
        {
            let grow = Aabb::new(b.min - Vec3::splat(0.02), b.max + Vec3::splat(0.02));
            g.box_edges(&grow, rgba(HIGHLIGHT, 1.0));
        }
    }

    if let Some((cells, size)) = input.cells {
        let h = size / 2.0;
        for s in strips(cells.iter().copied(), size) {
            let [a, b] = [s.from, s.to].map(|p| Vec3::from(p) + Vec3::Y * 0.03);
            let c = if s.reached {
                [0.05, 0.75, 0.2, 0.22]
            } else {
                [0.9, 0.1, 0.08, 0.28]
            };
            g.overlay.quad(
                [
                    a + Vec3::new(-h, 0.0, h),
                    b + Vec3::new(h, 0.0, h),
                    b + Vec3::new(h, 0.0, -h),
                    a + Vec3::new(-h, 0.0, -h),
                ],
                c,
            );
        }
    }

    for l in input.lines {
        add_line(&mut g, l);
    }

    // A faint ground grid at the bottom of the level, for scale.
    let bounds = input
        .built
        .bounds
        .unwrap_or(Aabb::new(Vec3::splat(-10.0), Vec3::splat(10.0)));
    let y = bounds.min.y.min(0.0) - 0.25;
    let pad = 20.0;
    let (x0, x1) = ((bounds.min.x - pad).floor(), (bounds.max.x + pad).ceil());
    let (z0, z1) = ((bounds.min.z - pad).floor(), (bounds.max.z + pad).ceil());
    let base = g.glass.vertices.len() as u32;
    for (x, z) in [(x0, z1), (x1, z1), (x1, z0), (x0, z0)] {
        g.glass.vertices.push(Vertex {
            pos: [x, y, z],
            normal: [0.0, 1.0, 0.0],
            color: rgba(input.backdrop.ground, 0.55),
            grid: 1.0,
            material: MATTE,
            uv: [0.0; 2],
            light: OPEN,
            spot: NOWHERE,
        });
    }
    g.glass
        .indices
        .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    g
}

fn add_line(g: &mut Geometry, l: &Line) {
    let [r, gr, b, a] = l.color;
    let c = rgba([r, gr, b], a);
    if l.width > 0.0 {
        g.ribbon(l.a, l.b, l.width, c);
    } else {
        g.line(l.a, l.b, c);
    }
}

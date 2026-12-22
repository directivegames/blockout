//! Free-form solids: corners with flat faces stretched around them, like a
//! cloth pulled tight. Always convex: no dents. A brush is one of these, and
//! a curve is a row of thin ones.

use std::collections::BTreeSet;

use glam::{Vec2, Vec3};

use crate::geom::{Aabb, Mesh};
use crate::level::Curve;

/// Corners closer than this to a face lie on it, in metres.
const ON_FACE: f32 = 1e-3;

/// A flat side of a [`Hull`].
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    /// Points out of the solid.
    pub normal: Vec3,
    /// How far the face's plane is from the origin, along the normal.
    pub dist: f32,
    /// Corners, counter-clockwise seen from outside.
    pub corners: Vec<Vec3>,
}

impl Face {
    /// The steepness, in degrees: 0 for a level top, 90 for a wall.
    pub fn slope(&self) -> f32 {
        self.normal.y.clamp(-1.0, 1.0).acos().to_degrees()
    }

    /// The height of the face's plane at (x, z).
    fn height(&self, x: f32, z: f32) -> f32 {
        (self.dist - self.normal.x * x - self.normal.z * z) / self.normal.y
    }
}

/// What a shape takes up in a small square seen from above.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cover {
    pub bottom: f32,
    pub top: f32,
    /// The steepness of the top there, in degrees.
    pub slope: f32,
}

/// A convex solid.
#[derive(Debug, Clone, PartialEq)]
pub struct Hull {
    pub corners: Vec<Vec3>,
    pub faces: Vec<Face>,
    /// The lines drawn over the faces.
    pub edges: Vec<[Vec3; 2]>,
    pub bounds: Aabb,
    /// The outline seen from above, as (x, z).
    pub outline: Vec<Vec2>,
}

impl Hull {
    /// The solid around `points`. `None` when they are all in one plane.
    /// Points inside it are left out.
    pub fn new(points: &[Vec3]) -> Option<Self> {
        let mut p: Vec<Vec3> = Vec::with_capacity(points.len());
        for v in points {
            if !p.iter().any(|q| q.distance_squared(*v) < 1e-8) {
                p.push(*v);
            }
        }
        // The plane through any three points is a face when every other
        // point is on one side of it.
        let mut found: Vec<(Vec3, Vec<usize>)> = Vec::new();
        for i in 0..p.len() {
            for j in i + 1..p.len() {
                for k in j + 1..p.len() {
                    let known = |f: &(Vec3, Vec<usize>)| {
                        f.1.contains(&i) && f.1.contains(&j) && f.1.contains(&k)
                    };
                    if found.iter().any(known) {
                        continue;
                    }
                    let cross = (p[j] - p[i]).cross(p[k] - p[i]);
                    let long = (p[j] - p[i]).length().max((p[k] - p[i]).length());
                    // Three points nearly in a line do not say which way
                    // the plane faces.
                    if cross.length() < ON_FACE * long {
                        continue;
                    }
                    let mut n = cross.normalize();
                    let (mut over, mut under) = (false, false);
                    let mut on = Vec::new();
                    for (m, q) in p.iter().enumerate() {
                        let d = n.dot(*q - p[i]);
                        if d > ON_FACE {
                            over = true;
                        } else if d < -ON_FACE {
                            under = true;
                        } else {
                            on.push(m);
                        }
                        if over && under {
                            break;
                        }
                    }
                    if over == under {
                        // Points on both sides, or all in one plane.
                        continue;
                    }
                    if over {
                        n = -n;
                    }
                    let same = |f: &(Vec3, Vec<usize>)| {
                        f.0.dot(n) > 0.9999 && on.iter().filter(|c| f.1.contains(c)).count() >= 3
                    };
                    if !found.iter().any(same) {
                        found.push((n, on));
                    }
                }
            }
        }
        if found.len() < 4 {
            return None;
        }
        let mut faces = Vec::with_capacity(found.len());
        let mut lines = BTreeSet::new();
        let mut used = BTreeSet::new();
        for (n, mut on) in found {
            let mid = on.iter().map(|&i| p[i]).sum::<Vec3>() / on.len() as f32;
            let u = n.any_orthonormal_vector();
            let v = n.cross(u);
            let angle = |i: &usize| {
                let d = p[*i] - mid;
                d.dot(v).atan2(d.dot(u))
            };
            on.sort_by(|a, b| angle(a).total_cmp(&angle(b)));
            for (k, &a) in on.iter().enumerate() {
                let b = on[(k + 1) % on.len()];
                lines.insert((a.min(b), a.max(b)));
                used.insert(a);
            }
            faces.push(Face {
                normal: n,
                dist: on.iter().map(|&i| n.dot(p[i])).fold(f32::MIN, f32::max),
                corners: on.iter().map(|&i| p[i]).collect(),
            });
        }
        let corners: Vec<Vec3> = used.into_iter().map(|i| p[i]).collect();
        let min = corners.iter().copied().reduce(Vec3::min)?;
        let max = corners.iter().copied().reduce(Vec3::max)?;
        Some(Self {
            outline: outline(&corners),
            bounds: Aabb { min, max },
            edges: lines.into_iter().map(|(a, b)| [p[a], p[b]]).collect(),
            corners,
            faces,
        })
    }

    /// Where the vertical line at (x, z) enters and leaves the solid.
    pub fn column(&self, x: f32, z: f32) -> Option<Cover> {
        let (mut bottom, mut top, mut slope) = (f32::MIN, f32::MAX, 0.0);
        for f in &self.faces {
            if f.normal.y > 1e-3 {
                let y = f.height(x, z);
                if y < top {
                    (top, slope) = (y, f.slope());
                }
            } else if f.normal.y < -1e-3 {
                bottom = bottom.max(f.height(x, z));
            } else if f.normal.x * x + f.normal.z * z > f.dist + 1e-4 {
                return None;
            }
        }
        (bottom <= top).then_some(Cover { bottom, top, slope })
    }

    /// The part of the solid over the square around (x, z) of half-size
    /// `half`: as at its middle, or if the solid only reaches into a side of
    /// it, from its lowest to its highest point there.
    pub fn cover(&self, x: f32, z: f32, half: f32) -> Option<Cover> {
        let b = &self.bounds;
        if x + half <= b.min.x || x - half >= b.max.x || z + half <= b.min.z || z - half >= b.max.z
        {
            return None;
        }
        if let Some(c) = self.column(x, z) {
            return Some(c);
        }
        let mut out: Option<Cover> = None;
        for f in &self.faces {
            let mut poly = f.corners.clone();
            for (axis, at, keep_over) in [
                (0, x - half, true),
                (0, x + half, false),
                (2, z - half, true),
                (2, z + half, false),
            ] {
                poly = clip(&poly, axis, at, keep_over);
            }
            for p in &poly {
                let c = out.get_or_insert(Cover {
                    bottom: p.y,
                    top: p.y,
                    slope: f.slope(),
                });
                c.bottom = c.bottom.min(p.y);
                // At the same height the flatter face is the one to stand on.
                if p.y > c.top + 1e-4 {
                    (c.top, c.slope) = (p.y, f.slope());
                } else if p.y > c.top - 1e-4 {
                    c.slope = c.slope.min(f.slope());
                }
            }
        }
        out
    }

    pub fn contains(&self, p: Vec3) -> bool {
        self.faces.iter().all(|f| f.normal.dot(p) <= f.dist)
    }

    /// Where a ray first enters the solid, as a distance along `dir`.
    pub fn ray(&self, origin: Vec3, dir: Vec3) -> Option<f32> {
        let (mut enter, mut leave) = (0.0f32, f32::INFINITY);
        for f in &self.faces {
            let toward = f.normal.dot(dir);
            let inside = f.dist - f.normal.dot(origin);
            if toward.abs() < 1e-9 {
                if inside < 0.0 {
                    return None;
                }
            } else if toward < 0.0 {
                enter = enter.max(inside / toward);
            } else {
                leave = leave.min(inside / toward);
            }
        }
        (enter <= leave).then_some(enter)
    }

    pub fn mesh(&self, mesh: &mut Mesh) {
        for f in &self.faces {
            mesh.polygon(&f.corners, f.normal);
        }
    }
}

/// The part of a polygon on one side of a plane across an axis.
fn clip(poly: &[Vec3], axis: usize, at: f32, keep_over: bool) -> Vec<Vec3> {
    let side = |p: &Vec3| {
        if keep_over {
            p[axis] - at
        } else {
            at - p[axis]
        }
    };
    let mut out = Vec::with_capacity(poly.len() + 1);
    for (i, a) in poly.iter().enumerate() {
        let b = &poly[(i + 1) % poly.len()];
        let (da, db) = (side(a), side(b));
        if da >= 0.0 {
            out.push(*a);
        }
        if (da > 0.0 && db < 0.0) || (da < 0.0 && db > 0.0) {
            out.push(a.lerp(*b, da / (da - db)));
        }
    }
    out
}

/// The outline of points seen from above, going around once.
fn outline(points: &[Vec3]) -> Vec<Vec2> {
    let mut p: Vec<Vec2> = points.iter().map(|v| Vec2::new(v.x, v.z)).collect();
    p.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    p.dedup_by(|a, b| a.distance_squared(*b) < 1e-8);
    if p.len() < 3 {
        return p;
    }
    let half = |list: &mut dyn Iterator<Item = &Vec2>| {
        let mut out: Vec<Vec2> = Vec::new();
        for &v in list {
            while out.len() >= 2 {
                let (a, b) = (out[out.len() - 2], out[out.len() - 1]);
                if (b - a).perp_dot(v - b) > 1e-7 {
                    break;
                }
                out.pop();
            }
            out.push(v);
        }
        out.pop();
        out
    };
    let mut out = half(&mut p.iter());
    out.extend(half(&mut p.iter().rev()));
    out
}

/// The flat parts a curve is cut into stay this close to it, in metres.
const CURVE_ERROR: f32 = 0.03;

/// A curve, cut into a net of places.
struct Net {
    /// Row after row.
    grid: Vec<Vec<Vec3>>,
    /// The way the sheet faces at each place, not of length 1.
    out_of: Vec<Vec<Vec3>>,
    /// Where on the picture each place is.
    uv: Vec<Vec<Vec2>>,
}

fn net(c: &Curve) -> Option<Net> {
    let (cols, rows) = c.size();
    if cols < 3 || rows < 3 {
        return None;
    }
    let base = Vec3::new(c.x, c.y, c.z);
    let at = |i: usize, j: usize| base + Vec3::from(c.points[j * cols + i]);
    // Every stretch between two of the points the curve goes through gets
    // as many parts as its bend needs.
    let parts = |n: usize, across: usize, get: &dyn Fn(usize, usize) -> Vec3| -> Vec<usize> {
        (0..n / 2)
            .map(|s| {
                let bend = (0..across)
                    .map(|k| {
                        let [a, b, c] = [0, 1, 2].map(|d| get(s * 2 + d, k));
                        (a - 2.0 * b + c).length()
                    })
                    .fold(0.0, f32::max);
                ((bend / (4.0 * CURVE_ERROR)).sqrt().ceil() as usize).clamp(1, 12)
            })
            .collect()
    };
    let us = steps(&parts(cols, rows, &|i, k| at(i, k)));
    let vs = steps(&parts(rows, cols, &|j, k| at(k, j)));
    let on_net = |at: &dyn Fn(usize, usize) -> Vec3| -> Vec<Vec<Vec3>> {
        let row = |&(j, v): &(usize, f32)| {
            let place = |&(i, u): &(usize, f32)| {
                let row = |k: usize| bend(at(i, j + k), at(i + 1, j + k), at(i + 2, j + k), u);
                bend(row(0), row(1), row(2), v)
            };
            us.iter().map(place).collect()
        };
        vs.iter().map(row).collect()
    };
    let grid = on_net(&at);
    let uv = if c.uv.len() == c.points.len() {
        on_net(&|i, j| Vec2::from(c.uv[j * cols + i]).extend(0.0))
    } else {
        along(&grid)
    };
    let (nu, nv) = (us.len(), vs.len());
    // The solids meet in the middle between their faces' directions, so the
    // curve has no cracks.
    let mut out_of = vec![vec![Vec3::ZERO; nu]; nv];
    for j in 0..nv - 1 {
        for i in 0..nu - 1 {
            let (a, b) = (grid[j][i], grid[j][i + 1]);
            let (c, d) = (grid[j + 1][i + 1], grid[j + 1][i]);
            let n = (c - a).cross(d - b).normalize_or_zero();
            for (y, x) in [(j, i), (j, i + 1), (j + 1, i + 1), (j + 1, i)] {
                out_of[y][x] += n;
            }
        }
    }
    let uv = uv.into_iter();
    Some(Net {
        grid,
        out_of,
        uv: uv
            .map(|row| row.into_iter().map(|p| p.truncate()).collect())
            .collect(),
    })
}

/// How far along the sheet each place is, in metres.
fn along(grid: &[Vec<Vec3>]) -> Vec<Vec<Vec3>> {
    let mut out = vec![vec![Vec3::ZERO; grid[0].len()]; grid.len()];
    for j in 0..grid.len() {
        for i in 0..grid[0].len() {
            if i > 0 {
                out[j][i].x = out[j][i - 1].x + grid[j][i].distance(grid[j][i - 1]);
            }
            if j > 0 {
                out[j][i].y = out[j - 1][i].y + grid[j][i].distance(grid[j - 1][i]);
            }
        }
    }
    out
}

/// A curve as a sheet without thickness, seen from both sides: its
/// triangles, and where on a picture that covers `size` metres each corner
/// is.
pub fn curve_sheet(c: &Curve, size: f32) -> (Mesh, Vec<[f32; 2]>) {
    let (mut mesh, mut uv) = (Mesh::default(), Vec::new());
    let Some(net) = net(c) else {
        return (mesh, uv);
    };
    let scale = if c.uv.is_empty() { 1.0 / size } else { 1.0 };
    let width = net.grid[0].len() as u32;
    for side in [1.0, -1.0] {
        let first = mesh.positions.len() as u32;
        for (j, row) in net.grid.iter().enumerate() {
            for (i, p) in row.iter().enumerate() {
                let n = net.out_of[j][i].normalize_or(Vec3::Y) * side;
                mesh.positions.push(p.to_array());
                mesh.normals.push(n.to_array());
                uv.push((net.uv[j][i] * scale).to_array());
            }
        }
        for j in 0..net.grid.len() as u32 - 1 {
            for i in 0..width - 1 {
                let a = first + j * width + i;
                let (b, c, d) = (a + 1, a + width + 1, a + width);
                if side > 0.0 {
                    mesh.indices.extend([a, b, c, a, c, d]);
                } else {
                    mesh.indices.extend([a, c, b, a, d, c]);
                }
            }
        }
    }
    (mesh, uv)
}

/// The thin solids that make up a curve.
pub fn curve_hulls(c: &Curve) -> Vec<Hull> {
    let Some(Net { grid, out_of, .. }) = net(c) else {
        return Vec::new();
    };
    let (nu, nv) = (grid[0].len(), grid.len());
    let half = c.thick.max(0.02) / 2.0;
    let mut out = Vec::new();
    for j in 0..nv - 1 {
        for i in 0..nu - 1 {
            let spots = [(j, i), (j, i + 1), (j + 1, i + 1), (j + 1, i)];
            let [a, b, c, d] = spots.map(|(y, x)| grid[y][x]);
            let n = (c - a).cross(d - b).normalize_or_zero();
            let flat = n.dot(b - a).abs().max(n.dot(d - a).abs()) < 2e-3;
            let halves: &[&[usize]] = if flat {
                &[&[0, 1, 2, 3]]
            } else {
                &[&[0, 1, 2], &[0, 2, 3]]
            };
            // Lines only along the curve's own rim.
            let mut rim = Vec::new();
            for (on, line) in [
                (j == 0, [a, b]),
                (i + 2 == nu, [b, c]),
                (j + 2 == nv, [c, d]),
                (i == 0, [d, a]),
            ] {
                if on {
                    rim.push(line);
                }
            }
            for part in halves {
                let mut points = Vec::with_capacity(8);
                for &k in *part {
                    let (y, x) = spots[k];
                    let side = out_of[y][x].try_normalize().unwrap_or(n) * half;
                    points.push(grid[y][x] + side);
                    points.push(grid[y][x] - side);
                }
                if let Some(mut h) = Hull::new(&points) {
                    h.edges = std::mem::take(&mut rim);
                    out.push(h);
                }
            }
        }
    }
    out
}

/// A point on the bend from `a` to `c`, pulled toward `b`.
fn bend(a: Vec3, b: Vec3, c: Vec3, t: f32) -> Vec3 {
    let s = 1.0 - t;
    a * (s * s) + b * (2.0 * s * t) + c * (t * t)
}

/// Every place along the stretches: the first of its three points, and how
/// far along it is.
fn steps(parts: &[usize]) -> Vec<(usize, f32)> {
    let mut out = vec![(0, 0.0)];
    for (s, &n) in parts.iter().enumerate() {
        out.extend((1..=n).map(|k| (s * 2, k as f32 / n as f32)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube() -> Vec<Vec3> {
        (0..8u8)
            .map(|i| Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2 & 1) as f32))
            .collect()
    }

    #[test]
    fn eight_corners_make_a_cube_and_a_point_inside_is_left_out() {
        let mut points = cube();
        points.push(Vec3::splat(0.4));
        let h = Hull::new(&points).unwrap();
        assert_eq!((h.faces.len(), h.edges.len(), h.corners.len()), (6, 12, 8));
        assert_eq!(h.outline.len(), 4);
        assert!(h.contains(Vec3::splat(0.5)) && !h.contains(Vec3::new(0.5, 1.1, 0.5)));
        let down = h.ray(Vec3::new(0.5, 3.0, 0.5), Vec3::NEG_Y).unwrap();
        assert!((down - 2.0).abs() < 1e-5);
        // Every face looks outwards.
        let mut mesh = Mesh::default();
        h.mesh(&mut mesh);
        for t in mesh.indices.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(mesh.positions[t[k] as usize]));
            assert!((b - a).cross(c - a).dot(a - Vec3::splat(0.5)) > 0.0);
        }
    }

    #[test]
    fn points_in_one_plane_make_nothing() {
        let flat: Vec<Vec3> = cube()
            .into_iter()
            .map(|p| p * Vec3::new(1.0, 0.0, 1.0))
            .collect();
        assert!(Hull::new(&flat).is_none());
    }

    #[test]
    fn a_slope_covers_a_square_at_the_height_of_its_middle() {
        // A roof: a ridge along x at z = 1, down to the ground at z = 0 and 2.
        let mut points = Vec::new();
        for x in [0.0, 4.0] {
            for (y, z) in [(0.0, 0.0), (1.0, 1.0), (0.0, 2.0)] {
                points.push(Vec3::new(x, y, z));
            }
        }
        let h = Hull::new(&points).unwrap();
        let c = h.cover(2.0, 0.5, 0.1).unwrap();
        assert!(
            (c.top - 0.5).abs() < 1e-4 && (c.slope - 45.0).abs() < 0.01,
            "{c:?}"
        );
        // Only its end is in this square.
        let c = h.cover(-0.05, 1.0, 0.1).unwrap();
        assert!((c.top - 1.0).abs() < 1e-3, "{c:?}");
        assert_eq!(h.cover(-0.2, 1.0, 0.1), None);
    }

    #[test]
    fn a_curve_stays_close_to_the_round_it_stands_for() {
        // A quarter pipe: three points are close to a quarter of a circle.
        let mut points = Vec::new();
        for z in [0.0, 1.0, 2.0] {
            for (x, y) in [(0.0, 0.0), (2.0, 0.0), (2.0, 2.0)] {
                points.push([x, y, z]);
            }
        }
        let c = Curve {
            points,
            width: 3,
            thick: 0.04,
            ..Curve::default()
        };
        let hulls = curve_hulls(&c);
        assert!((4..=12).contains(&hulls.len()), "{}", hulls.len());
        // Half way along, the bend is a quarter of the way to its pull.
        let mid = Vec3::new(1.5, 0.5, 1.0);
        let near = hulls.iter().any(|h| {
            let b = &h.bounds;
            mid.clamp(b.min, b.max).distance(mid) < 0.05
        });
        assert!(near);
    }

    #[test]
    fn a_sheet_has_two_sides_and_the_picture_goes_along_it() {
        let c = Curve::default();
        let (mesh, uv) = curve_sheet(&c, 2.0);
        assert_eq!(mesh.positions.len(), uv.len());
        for t in mesh.indices.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(mesh.positions[t[k] as usize]));
            let n = Vec3::from(mesh.normals[t[0] as usize]);
            assert!((b - a).cross(c - a).dot(n) > 0.0);
        }
        // The arch is 2 m deep: one picture.
        let deep = uv.iter().map(|v| v[1]).fold(0.0, f32::max);
        assert!((deep - 1.0).abs() < 1e-4, "{deep}");
        // Given places win.
        let given = Curve {
            uv: vec![[0.5, 0.25]; c.points.len()],
            ..c
        };
        assert!(curve_sheet(&given, 2.0).1.iter().all(|v| *v == [0.5, 0.25]));
    }
}

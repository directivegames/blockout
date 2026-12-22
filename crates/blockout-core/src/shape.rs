//! The corners and sides of a piece, and moving them: how a block becomes a
//! wedge, and how a room gets one wall further out.

use anyhow::{Result, bail};
use glam::Vec3;

use crate::floor::round;
use crate::geom::Aabb;
use crate::hull::Hull;
use crate::level::{Brush, Dir, Level, Piece};
use crate::material::{Skin, skin_for};

/// How near a place must be to a corner to mean it, in metres.
const SAME: f32 = 2e-3;

/// A flat side of a piece.
#[derive(Debug, Clone, PartialEq)]
pub struct Side {
    /// Points out of the piece.
    pub normal: Vec3,
    /// Which of the [`points`] it goes through, once around.
    pub corners: Vec<usize>,
}

/// The place and size of a piece that is a box.
fn box_of(piece: &Piece) -> Option<Aabb> {
    // Those that are not a box have no size of their own, or no place.
    if matches!(
        piece,
        Piece::Pillar(_) | Piece::Brush(_) | Piece::Curve(_) | Piece::Opening(_)
    ) {
        return None;
    }
    let ([x, y, z], [w, h, d]) = (piece.position()?, piece.size()?);
    Some(Aabb::footprint(x, y, z, w, h, d))
}

/// The corners of a piece that can be moved, always in the same order. Those
/// of a curve are the points it is pulled toward. Pillars, openings, markers,
/// lamps and notes have none.
pub fn points(piece: &Piece) -> Vec<Vec3> {
    match piece {
        Piece::Brush(b) => return b.corners(),
        Piece::Curve(c) => {
            let at = Vec3::new(c.x, c.y, c.z);
            return c.points.iter().map(|p| at + Vec3::from(*p)).collect();
        }
        _ => {}
    }
    let Some(b) = box_of(piece) else {
        return Vec::new();
    };
    let corner = |i: usize| {
        Vec3::new(
            if i & 1 == 0 { b.min.x } else { b.max.x },
            if i & 2 == 0 { b.min.y } else { b.max.y },
            if i & 4 == 0 { b.min.z } else { b.max.z },
        )
    };
    let all = 0..8;
    match piece {
        // Without the two over its low end.
        Piece::Ramp(r) => {
            let low = |i: &usize| match r.up {
                Dir::North => i & 4 != 0,
                Dir::South => i & 4 == 0,
                Dir::East => i & 1 == 0,
                Dir::West => i & 1 != 0,
            };
            all.filter(|i| i & 2 == 0 || !low(i)).map(corner).collect()
        }
        _ => all.map(corner).collect(),
    }
}

/// The flat sides of a piece. A curve has none.
pub fn sides(piece: &Piece) -> Vec<Side> {
    if matches!(piece, Piece::Curve(_)) {
        return Vec::new();
    }
    sides_of(&points(piece))
}

fn sides_of(points: &[Vec3]) -> Vec<Side> {
    let Some(hull) = Hull::new(points) else {
        return Vec::new();
    };
    let side = |f: &crate::hull::Face| Side {
        normal: f.normal,
        // Two corners at one place are both on it.
        corners: f
            .corners
            .iter()
            .flat_map(|c| (0..points.len()).filter(|&i| points[i].distance(*c) < 1e-4))
            .collect(),
    };
    hull.faces.iter().map(side).collect()
}

/// Whether `p` is a corner of a solid, or on one of its edges: there two
/// sides or more meet.
fn on_edge(hull: &Hull, p: Vec3) -> bool {
    let on = |f: &&crate::hull::Face| (f.dist - f.normal.dot(p)).abs() < SAME;
    hull.faces.iter().filter(on).count() >= 2
}

/// The room there is inside sides that go through `points`. It is below 0
/// when they are inside out.
fn volume(sides: &[Side], points: &[Vec3]) -> f32 {
    let mid = points.iter().sum::<Vec3>() / points.len() as f32;
    let p = |i: usize| points[i] - mid;
    sides
        .iter()
        .flat_map(|s| s.corners.windows(2).map(|w| (s.corners[0], w[0], w[1])))
        .map(|(a, b, c)| p(a).dot(p(b).cross(p(c))) / 6.0)
        .sum()
}

/// Moves the corners of a piece that are at the places `corners`.
pub(crate) fn move_corners(
    level: &mut Level,
    index: usize,
    corners: &[[f32; 3]],
    by: [f32; 3],
) -> Result<()> {
    let piece = &level.pieces[index];
    let (name, kind) = (piece.name().to_string(), piece.kind());
    let old = points(piece);
    if old.is_empty() {
        bail!(
            "{name}: a {kind} has no corners to move. Rooms, blocks, ramps, brushes, curves and other boxes have"
        );
    }
    if by
        .iter()
        .chain(corners.iter().flatten())
        .any(|v| !v.is_finite())
    {
        bail!("{name}: corners and by must be numbers");
    }
    let mut moved = vec![false; old.len()];
    for c in corners {
        let mut found = false;
        for (i, p) in old.iter().enumerate() {
            if p.distance(Vec3::from(*c)) < SAME {
                (moved[i], found) = (true, true);
            }
        }
        if !found {
            let places: Vec<String> = old.iter().map(|p| format!("{:?}", p.to_array())).collect();
            bail!(
                "{name}: it has no corner at {c:?}. Its corners are at {}",
                places.join(", ")
            );
        }
    }
    let by = Vec3::from(by);
    let new: Vec<Vec3> = old
        .iter()
        .zip(&moved)
        .map(|(p, m)| if *m { *p + by } else { *p })
        .collect();
    match &mut level.pieces[index] {
        Piece::Curve(c) => {
            for (p, _) in c.points.iter_mut().zip(&moved).filter(|(_, m)| **m) {
                *p = (Vec3::from(*p) + by).to_array().map(fine);
            }
            Ok(())
        }
        Piece::Block(_) | Piece::Ramp(_) | Piece::Brush(_) => reshape(level, index, &old, &new),
        _ => stretch(level, index, &old, &moved, by),
    }
}

/// A tenth of a millimetre: coarser, and the corners of a slanted side would
/// no longer lie in one plane.
fn fine(v: f32) -> f32 {
    (v * 10_000.0).round() / 10_000.0
}

/// Gives a solid new corners. A block or ramp that no longer is one becomes
/// a brush.
fn reshape(level: &mut Level, index: usize, old: &[Vec3], new: &[Vec3]) -> Result<()> {
    let piece = &level.pieces[index];
    let name = piece.name().to_string();
    let before = sides_of(old);
    let (Some(was), Some(now)) = (Hull::new(old), Hull::new(new)) else {
        bail!("{name}: its corners would all be in one plane, so it would have no inside");
    };
    if volume(&before, new) <= 0.0 {
        bail!("{name}: that would turn it inside out");
    }
    let dent = |(a, b): (&Vec3, &Vec3)| on_edge(&was, *a) && !on_edge(&now, *b);
    if old.iter().zip(new).any(dent) {
        bail!("{name}: that would make a dent, and a brush has none. Use two pieces for it");
    }
    // Still a block or a ramp, only larger or smaller?
    if !matches!(piece, Piece::Brush(_)) {
        let mut same = piece.clone();
        same.set_box(&now.bounds);
        let there = points(&same);
        if there.iter().zip(new).all(|(a, b)| a.distance(*b) < 1e-3) {
            level.pieces[index] = same;
            return Ok(());
        }
    }
    let (skins, role) = match piece {
        Piece::Block(p) => (&p.skins, p.role),
        Piece::Ramp(p) => (&p.skins, p.role),
        Piece::Brush(p) => (&p.skins, p.role),
        _ => return Ok(()),
    };
    let skins = follow(skins, &before, &sides_of(new));
    let [x, y, z] = piece.position().unwrap_or_default();
    let at = Vec3::new(x, y, z);
    level.pieces[index] = Piece::Brush(Brush {
        name,
        x,
        y,
        z,
        points: new.iter().map(|p| (*p - at).to_array().map(fine)).collect(),
        role,
        skins,
    });
    Ok(())
}

/// The materials of a solid whose sides now face other ways: each side keeps
/// what the side it was had.
fn follow(skins: &[Skin], before: &[Side], now: &[Side]) -> Vec<Skin> {
    let mut out: Vec<Skin> = skins.iter().filter(|s| s.to.is_none()).cloned().collect();
    if out.len() == skins.len() {
        return out;
    }
    for side in now {
        let shared = |s: &&Side| {
            s.corners
                .iter()
                .filter(|c| side.corners.contains(c))
                .count()
        };
        let Some(was) = before.iter().max_by(|a, b| {
            let straight = |s: &Side| s.normal.dot(side.normal);
            (shared(a).cmp(&shared(b))).then(straight(a).total_cmp(&straight(b)))
        }) else {
            continue;
        };
        if let Some((skin, true)) = skin_for(skins, was.normal) {
            out.push(Skin {
                to: Some(side.normal.to_array().map(fine)),
                ..skin.clone()
            });
        }
    }
    out
}

/// Rooms, stairs and other boxes stay boxes: a corner takes the sides that
/// meet in it along.
fn stretch(level: &mut Level, index: usize, old: &[Vec3], moved: &[bool], by: Vec3) -> Result<()> {
    let piece = &level.pieces[index];
    let name = piece.name().to_string();
    let Some(mut b) = box_of(piece) else {
        return Ok(());
    };
    let all = moved.iter().all(|m| *m);
    for axis in 0..3 {
        let mid = (b.min[axis] + b.max[axis]) / 2.0;
        let on = |far: bool| {
            let mut at = old.iter().zip(moved);
            at.any(|(p, m)| *m && (p[axis] > mid) == far)
        };
        let (low, high) = (on(false), on(true));
        // Corners on both sides: that way it would have to become slanted.
        if low && high && !all {
            continue;
        }
        if low {
            b.min[axis] += by[axis];
        }
        if high {
            b.max[axis] += by[axis];
        }
        if b.max[axis] - b.min[axis] < 0.01 {
            bail!("{name}: that would leave nothing of it");
        }
    }
    let before = piece.position().unwrap_or_default();
    level.pieces[index].set_box(&b);
    let after = level.pieces[index].position().unwrap_or_default();
    let shift = [0, 1, 2].map(|i| after[i] - before[i]);
    match &mut level.pieces[index] {
        // Where they go stays as far away as it was.
        Piece::Lift(p) => {
            p.to_x = round(p.to_x + shift[0]);
            p.to_y = round(p.to_y + shift[1]);
            p.to_z = round(p.to_z + shift[2]);
        }
        Piece::JumpPad(p) => {
            p.to_x = round(p.to_x + shift[0]);
            p.to_y = round(p.to_y + shift[1]);
            p.to_z = round(p.to_z + shift[2]);
        }
        Piece::Room(r) if !all => {
            // Doors stay where they are, as long as the wall goes there.
            let (w, d) = (r.w, r.d);
            for p in &mut level.pieces {
                if let Piece::Opening(o) = p
                    && o.room == name
                {
                    let (shift, long) = if o.side.along_z() {
                        (shift[0], w)
                    } else {
                        (shift[2], d)
                    };
                    let most = ((long - o.width) / 2.0).max(0.0);
                    o.offset = round((o.offset - shift).clamp(-most, most));
                }
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Command, apply};
    use crate::geom::opening_box;
    use crate::level::{Block, Opening, Pillar, Preset, Ramp, Role, Room};

    fn level(pieces: Vec<Piece>) -> Level {
        let mut level = Level::new("t", Preset::Fps);
        level.pieces = pieces;
        level
    }

    /// A block of 2 m on the middle of the world.
    fn block() -> Level {
        level(vec![Piece::Block(Block {
            name: "a".into(),
            w: 2.0,
            h: 2.0,
            d: 2.0,
            role: Role::Cover,
            ..Block::default()
        })])
    }

    fn go(level: &mut Level, name: &str, corners: &[[f32; 3]], by: [f32; 3]) -> Result<()> {
        let (name, corners) = (name.to_string(), corners.to_vec());
        apply(level, &Command::MoveCorners { name, corners, by })?;
        level.validate()
    }

    const TOP: [[f32; 3]; 4] = [
        [-1.0, 2.0, -1.0],
        [1.0, 2.0, -1.0],
        [1.0, 2.0, 1.0],
        [-1.0, 2.0, 1.0],
    ];

    #[test]
    fn a_block_with_a_side_moved_is_still_a_block() {
        let mut l = block();
        go(&mut l, "a", &TOP, [0.0, 1.0, 0.0]).unwrap();
        let Piece::Block(b) = &l.pieces[0] else {
            panic!("{:?}", l.pieces[0]);
        };
        assert_eq!((b.y, b.h, b.w, b.d), (0.0, 3.0, 2.0, 2.0));
        let east = [TOP[1], TOP[2], [1.0, 0.0, -1.0], [1.0, 0.0, 1.0]];
        let mut l = block();
        go(&mut l, "a", &east, [1.0, 0.0, 0.0]).unwrap();
        let Piece::Block(b) = &l.pieces[0] else {
            panic!("{:?}", l.pieces[0]);
        };
        assert_eq!((b.x, b.w), (0.5, 3.0));
    }

    #[test]
    fn a_block_with_one_corner_moved_becomes_a_brush_and_keeps_its_role() {
        let mut l = block();
        let order = points(&l.pieces[0]);
        go(&mut l, "a", &TOP[2..3], [0.5, 1.0, 0.0]).unwrap();
        let Piece::Brush(b) = &l.pieces[0] else {
            panic!("{:?}", l.pieces[0]);
        };
        assert_eq!((b.name.as_str(), b.role), ("a", Role::Cover));
        for (was, is) in order.iter().zip(b.corners()) {
            let by = if was.to_array() == TOP[2] {
                Vec3::new(0.5, 1.0, 0.0)
            } else {
                Vec3::ZERO
            };
            assert_eq!(*was + by, is, "the corners keep their order");
        }
    }

    #[test]
    fn a_ramp_stays_a_ramp_while_it_is_one() {
        for up in Dir::ALL {
            let mut l = level(vec![Piece::Ramp(Ramp {
                name: "r".into(),
                up,
                ..Ramp::default()
            })]);
            let all = points(&l.pieces[0]);
            assert_eq!(all.len(), 6);
            let top: Vec<[f32; 3]> = all
                .iter()
                .filter(|p| p.y > 0.5)
                .map(|p| p.to_array())
                .collect();
            assert_eq!(top.len(), 2);
            go(&mut l, "r", &top, [0.0, 0.5, 0.0]).unwrap();
            assert!(matches!(&l.pieces[0], Piece::Ramp(r) if r.h == 1.5 && r.up == up));
            let top = [[top[0][0], 1.5, top[0][2]]];
            go(&mut l, "r", &top, [0.0, 0.5, 0.0]).unwrap();
            assert!(matches!(l.pieces[0], Piece::Brush(_)));
        }
    }

    #[test]
    fn dents_flat_shapes_and_shapes_inside_out_are_refused() {
        let mut l = block();
        let error = |l: &mut Level, corners: &[[f32; 3]], by| {
            let before = l.clone();
            let e = go(l, "a", corners, by).unwrap_err();
            assert_eq!(*l, before);
            format!("{e:#}")
        };
        assert!(error(&mut l, &TOP[..1], [1.5, -1.5, 1.5]).contains("dent"));
        // An upright edge, past the line between the two beside it.
        let edge = [TOP[2], [1.0, 0.0, 1.0]];
        assert!(error(&mut l, &edge, [-1.5, 0.0, -1.5]).contains("dent"));
        assert!(error(&mut l, &TOP, [0.0, -2.0, 0.0]).contains("one plane"));
        assert!(error(&mut l, &TOP, [0.0, -5.0, 0.0]).contains("inside out"));
        let e = error(&mut l, &[[9.0, 9.0, 9.0]], [1.0, 0.0, 0.0]);
        assert!(
            e.contains("no corner at") && e.contains("[-1.0, 0.0, -1.0]"),
            "{e}"
        );
    }

    #[test]
    fn corners_put_together_make_a_wedge_and_move_as_one_from_then_on() {
        let mut l = block();
        // The two top corners in the north, down onto the bottom ones.
        go(&mut l, "a", &TOP[..2], [0.0, -2.0, 0.0]).unwrap();
        assert_eq!(sides(&l.pieces[0]).len(), 5);
        go(&mut l, "a", &[[-1.0, 0.0, -1.0]], [-1.0, 0.0, 0.0]).unwrap();
        let there = Vec3::new(-2.0, 0.0, -1.0);
        let at = points(&l.pieces[0]);
        assert_eq!(at.iter().filter(|p| **p == there).count(), 2);
    }

    #[test]
    fn a_side_keeps_its_material_when_it_is_slanted() {
        let mut l = block();
        if let Piece::Block(b) = &mut l.pieces[0] {
            b.skins = vec![Skin {
                material: "moss".into(),
                to: Some([0.0, 1.0, 0.0]),
                ..Skin::default()
            }];
        }
        l.materials.push(crate::material::Material {
            name: "moss".into(),
            ..Default::default()
        });
        go(&mut l, "a", &TOP[..2], [0.0, -1.0, 0.0]).unwrap();
        let skins = l.pieces[0].skins();
        let up: Vec<_> = sides(&l.pieces[0])
            .into_iter()
            .filter(|s| skin_for(skins, s.normal).is_some())
            .collect();
        assert_eq!(up.len(), 1);
        assert!(up[0].normal.y > 0.8 && up[0].normal.z < -0.4, "{up:?}");
    }

    #[test]
    fn a_corner_of_a_room_takes_two_walls_along_and_leaves_the_doors() {
        let mut l = level(vec![
            Piece::Room(Room {
                name: "hall".into(),
                w: 8.0,
                d: 8.0,
                h: 3.0,
                ..Room::default()
            }),
            Piece::Opening(Opening {
                name: "door".into(),
                room: "hall".into(),
                side: Dir::North,
                offset: 1.0,
                ..Opening::default()
            }),
        ]);
        let door = |l: &Level| match &l.pieces[1] {
            Piece::Opening(o) => opening_box(l.room("hall").unwrap(), o).center(),
            _ => unreachable!(),
        };
        let was = door(&l);
        go(&mut l, "hall", &[[4.0, 0.0, 4.0]], [2.0, 0.0, 1.0]).unwrap();
        let r = l.room("hall").unwrap();
        assert_eq!((r.x, r.z, r.w, r.d, r.h), (1.0, 0.5, 10.0, 9.0, 3.0));
        assert!(door(&l).distance(was) < 1e-3);
        // One wall, sideways: there is nothing to do that way.
        let wall = [
            [6.0, 0.0, -4.0],
            [6.0, 0.0, 5.0],
            [6.0, 3.0, -4.0],
            [6.0, 3.0, 5.0],
        ];
        go(&mut l, "hall", &wall, [1.0, 0.0, 3.0]).unwrap();
        let r = l.room("hall").unwrap();
        assert_eq!((r.w, r.d), (11.0, 9.0));
    }

    #[test]
    fn a_pillar_says_that_it_has_no_corners() {
        let mut l = level(vec![Piece::Pillar(Pillar {
            name: "p".into(),
            ..Pillar::default()
        })]);
        let e = go(&mut l, "p", &[[0.0; 3]], [1.0, 0.0, 0.0]).unwrap_err();
        assert!(format!("{e:#}").contains("has no corners"));
    }
}

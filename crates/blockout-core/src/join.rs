//! Making one space of rooms that touch: the wall between them opens from
//! end to end.

use anyhow::{Result, bail};

use crate::floor::round;
use crate::geom::{Aabb, opening_box};
use crate::level::{Dir, Level, Opening, Piece, Room};

/// Walls this near to each other are one, in metres.
const TOUCH: f32 = 0.05;
/// A gap smaller than this is of no use.
const LEAST: f32 = 0.5;

/// What joining rooms did.
#[derive(Debug, Default)]
pub(crate) struct Joined {
    /// The new openings.
    pub created: Vec<String>,
    /// Doors and windows that were in the walls that are gone.
    pub deleted: Vec<String>,
}

/// From where to where a room goes: along x for 0, along z for 1.
fn span(r: &Room, axis: usize) -> (f32, f32) {
    let (mid, size) = if axis == 0 { (r.x, r.w) } else { (r.z, r.d) };
    (mid - size / 2.0, mid + size / 2.0)
}

/// The side of `a` that `b` stands against.
fn side_toward(a: &Room, b: &Room) -> Option<Dir> {
    let near = |p: f32, q: f32| (p - q).abs() <= TOUCH;
    // More than a corner of them must meet.
    let beside = |axis| {
        let ((a0, a1), (b0, b1)) = (span(a, axis), span(b, axis));
        a1.min(b1) - a0.max(b0) > TOUCH
    };
    let ((ax0, ax1), (bx0, bx1)) = (span(a, 0), span(b, 0));
    let ((az0, az1), (bz0, bz1)) = (span(a, 1), span(b, 1));
    if beside(1) && near(ax1, bx0) {
        Some(Dir::East)
    } else if beside(1) && near(ax0, bx1) {
        Some(Dir::West)
    } else if beside(0) && near(az1, bz0) {
        Some(Dir::South)
    } else if beside(0) && near(az0, bz1) {
        Some(Dir::North)
    } else {
        None
    }
}

/// The opening that takes away the wall between two rooms. `None`: they do
/// not touch.
fn gap(a: &Room, b: &Room) -> Result<Option<Opening>> {
    let pair = format!("{} and {}", a.name, b.name);
    if side_toward(a, b).is_none() {
        return Ok(None);
    }
    // The thicker wall takes the opening, so that it goes through both.
    let (a, b) = match (a.walls, b.walls) {
        (false, false) => bail!("{pair}: there is no wall between them"),
        (true, false) => (a, b),
        (false, true) => (b, a),
        (true, true) if b.wall > a.wall => (b, a),
        (true, true) => (a, b),
    };
    let Some(side) = side_toward(a, b) else {
        return Ok(None);
    };
    let axis = if side.along_z() { 0 } else { 1 };
    // Between the walls at its ends, which stay whole.
    let inside = |r: &Room| {
        let (lo, hi) = span(r, axis);
        let wall = if r.walls { r.wall / 2.0 } else { 0.0 };
        (lo + wall, hi - wall)
    };
    let ((a0, a1), (b0, b1)) = (inside(a), inside(b));
    let (from, to) = (a0.max(b0), a1.min(b1));
    let (bottom, top) = (a.y.max(b.y), (a.y + a.h).min(b.y + b.h));
    if to - from < LEAST {
        bail!(
            "{pair}: they share only {:.2} m of wall. Move one along the other, for at least {LEAST} m",
            (to - from).max(0.0)
        );
    }
    if top - bottom < LEAST {
        bail!(
            "{pair}: one is above the other, so no opening goes from floor to floor. Use stairs and a hole"
        );
    }
    let mid = if axis == 0 { a.x } else { a.z };
    Ok(Some(Opening {
        name: format!("{}_to_{}", a.name, b.name),
        room: a.name.clone(),
        side,
        offset: round((from + to) / 2.0 - mid),
        width: round(to - from),
        height: round(top - bottom),
        sill: round(bottom - a.y),
    }))
}

/// Whether `outer` reaches at least as far as `inner`, along the wall and up.
fn holds(outer: &Aabb, inner: &Aabb) -> bool {
    // Across the wall they may differ: each room has its own thickness.
    let e = 0.11;
    (0..3).all(|i| outer.min[i] <= inner.min[i] + e && outer.max[i] >= inner.max[i] - e)
}

/// Opens the walls between those of the rooms that touch.
pub(crate) fn join(level: &mut Level, names: &[String]) -> Result<Joined> {
    let mut rooms = Vec::new();
    for name in names {
        match level.room(name) {
            Some(r) if !rooms.contains(r) => rooms.push(r.clone()),
            Some(_) => {}
            None => bail!("{name}: only rooms can be joined"),
        }
    }
    if rooms.len() < 2 {
        bail!("name two or more rooms to join");
    }
    let mut out = Joined::default();
    let mut open_already = false;
    for (i, a) in rooms.iter().enumerate() {
        for b in &rooms[i + 1..] {
            let Some(mut new) = gap(a, b)? else { continue };
            let Some(owner) = level.room(&new.room) else {
                continue;
            };
            let hole = opening_box(owner, &new);
            let others: Vec<(String, Aabb)> = level
                .pieces
                .iter()
                .filter_map(|p| match p {
                    Piece::Opening(o) if o.room == a.name || o.room == b.name => {
                        Some((o.name.clone(), opening_box(level.room(&o.room)?, o)))
                    }
                    _ => None,
                })
                .collect();
            if others.iter().any(|(_, o)| holds(o, &hole)) {
                open_already = true;
                continue;
            }
            for (name, o) in others {
                if holds(&hole, &o) {
                    level.pieces.retain(|p| p.name() != name);
                    out.deleted.push(name);
                }
            }
            new.name = level.unique_name(&new.name);
            out.created.push(new.name.clone());
            level.pieces.push(Piece::Opening(new));
        }
    }
    if out.created.is_empty() {
        let list = names.join(", ");
        if open_already {
            bail!("{list}: the wall between them is open already");
        }
        bail!(
            "{list}: none of them touch. Move one until the middle of its wall is on that of the other: V snaps them together"
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Applied, Command, apply};
    use crate::geom::{Part, build};
    use crate::level::Preset;

    fn room(name: &str, x: f32, z: f32, w: f32, d: f32) -> Piece {
        Piece::Room(Room {
            name: name.into(),
            x,
            z,
            w,
            d,
            h: 3.0,
            ..Room::default()
        })
    }

    fn level(pieces: Vec<Piece>) -> Level {
        let mut level = Level::new("t", Preset::Fps);
        level.pieces = pieces;
        level
    }

    /// An L: "b" is against the south end of the east wall of "a".
    fn corner() -> Level {
        level(vec![
            room("a", 0.0, 0.0, 8.0, 8.0),
            room("b", 7.0, 2.0, 6.0, 4.0),
        ])
    }

    fn go(level: &mut Level, names: &[&str]) -> Result<Applied> {
        let names = names.iter().map(|n| n.to_string()).collect();
        let done = apply(level, &Command::Join { names })?;
        level.validate()?;
        Ok(done)
    }

    fn error(level: &mut Level, names: &[&str]) -> String {
        format!("{:#}", go(level, names).unwrap_err())
    }

    /// Whether a wall is at this place.
    fn walled(level: &Level, at: [f32; 3]) -> bool {
        let at = at.into();
        let built = build(level);
        let mut walls = built.solids.iter().filter(|s| s.part != Part::Floor);
        walls.any(|s| {
            let b = s.shape.bounds();
            b.min.cmplt(at).all() && b.max.cmpgt(at).all()
        })
    }

    #[test]
    fn joining_opens_the_wall_between_two_rooms_and_no_other() {
        for names in [["a", "b"], ["b", "a"]] {
            let mut l = corner();
            assert!(walled(&l, [4.0, 1.0, 2.0]));
            let done = go(&mut l, &names).unwrap();
            assert_eq!(done.created.len(), 1);
            for z in [0.2, 2.0, 3.8] {
                for y in [0.1, 2.9] {
                    assert!(!walled(&l, [4.0, y, z]), "open at {y}, {z}");
                }
            }
            // The rest of that wall, and the walls at the ends of the gap.
            assert!(walled(&l, [4.0, 1.0, -2.0]));
            for x in [3.95, 4.05] {
                assert!(walled(&l, [x, 1.0, 3.95]), "no notch at {x}");
            }
            assert!(walled(&l, [4.05, 1.0, 0.05]));
        }
    }

    #[test]
    fn every_two_that_touch_are_joined_on_any_side() {
        let mut l = level(vec![
            room("mid", 0.0, 0.0, 4.0, 4.0),
            room("north", 0.0, -4.0, 4.0, 4.0),
            room("south", 0.0, 4.0, 4.0, 4.0),
            room("west", -4.0, 0.0, 4.0, 4.0),
            room("east", 4.0, 0.0, 4.0, 4.0),
        ]);
        let done = go(&mut l, &["mid", "north", "south", "west", "east"]).unwrap();
        // Rooms that meet only in a corner are left alone.
        assert_eq!(done.created.len(), 4);
        for at in [
            [0.0, 1.0, -2.0],
            [0.0, 1.0, 2.0],
            [-2.0, 1.0, 0.0],
            [2.0, 1.0, 0.0],
        ] {
            assert!(!walled(&l, at), "{at:?}");
        }
    }

    #[test]
    fn a_door_in_the_wall_goes_and_other_doors_stay() {
        let mut l = corner();
        for (name, room, side, offset) in [
            ("inner", "b", Dir::West, 0.0),
            ("outer", "a", Dir::East, -2.0),
            ("north", "a", Dir::North, 0.0),
        ] {
            l.pieces.push(Piece::Opening(Opening {
                name: name.into(),
                room: room.into(),
                side,
                offset,
                ..Opening::default()
            }));
        }
        let done = go(&mut l, &["a", "b"]).unwrap();
        assert_eq!(done.deleted, ["inner"]);
        assert!(l.get("outer").is_some() && l.get("north").is_some());
    }

    #[test]
    fn rooms_of_other_heights_open_as_far_as_both_go() {
        let mut l = corner();
        if let Piece::Room(b) = &mut l.pieces[1] {
            (b.y, b.h) = (0.25, 5.0);
        }
        go(&mut l, &["a", "b"]).unwrap();
        let Some(Piece::Opening(o)) = l.pieces.last() else {
            unreachable!()
        };
        assert_eq!((o.sill, o.height), (0.25, 2.75));
    }

    #[test]
    fn what_cannot_be_joined_says_why() {
        let mut l = corner();
        assert!(error(&mut l, &["a"]).contains("two or more"));
        go(&mut l, &["a", "b"]).unwrap();
        assert!(error(&mut l, &["a", "b"]).contains("open already"));
        let mut l = corner();
        if let Piece::Room(b) = &mut l.pieces[1] {
            b.x = 8.0;
        }
        assert!(error(&mut l, &["a", "b"]).contains("none of them touch"));
        let mut l = corner();
        if let Piece::Room(b) = &mut l.pieces[1] {
            b.y = 4.0;
        }
        assert!(error(&mut l, &["a", "b"]).contains("above the other"));
    }
}

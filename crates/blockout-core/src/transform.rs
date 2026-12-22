//! Turning and scaling pieces, and the sizes and corners an editor needs
//! for it.

use anyhow::{Result, bail};
use glam::Vec3;

use crate::floor::round;
use crate::geom::{Aabb, piece_bounds};
use crate::level::{Level, Piece};
use crate::material::Skin;

/// The corners of a brush keep a tenth of a millimetre: coarser, and the
/// four corners of a side would no longer lie in one plane.
fn fine(v: f32) -> f32 {
    (v * 10_000.0).round() / 10_000.0
}

/// A turn seen from above, clockwise.
#[derive(Clone, Copy)]
struct Turn {
    sin: f32,
    cos: f32,
    /// Whole quarter turns, if it is that.
    quarters: Option<u32>,
}

impl Turn {
    fn new(degrees: f32) -> Self {
        let q = degrees / 90.0;
        if (q - q.round()).abs() < 1e-4 {
            // Exact, so that boxes stay on the grid.
            let quarters = (q.round() as i64).rem_euclid(4) as u32;
            let (sin, cos) = [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0)][quarters as usize];
            return Self {
                sin,
                cos,
                quarters: Some(quarters),
            };
        }
        let (sin, cos) = degrees.to_radians().sin_cos();
        Self {
            sin,
            cos,
            quarters: None,
        }
    }

    fn turn(self, x: f32, z: f32) -> (f32, f32) {
        (x * self.cos - z * self.sin, x * self.sin + z * self.cos)
    }

    fn around(self, x: f32, z: f32, about: [f32; 2]) -> (f32, f32) {
        let (x, z) = self.turn(x - about[0], z - about[1]);
        (round(x + about[0]), round(z + about[1]))
    }
}

impl Piece {
    /// Its place, to change. Openings have none of their own.
    fn place_mut(&mut self) -> Option<[&mut f32; 3]> {
        macro_rules! place {
            ($p:expr) => {
                Some([&mut $p.x, &mut $p.y, &mut $p.z])
            };
        }
        match self {
            Piece::Room(p) => place!(p),
            Piece::Block(p) => place!(p),
            Piece::Ramp(p) => place!(p),
            Piece::Stairs(p) => place!(p),
            Piece::Pillar(p) => place!(p),
            Piece::Brush(p) => place!(p),
            Piece::Curve(p) => place!(p),
            Piece::Lift(p) => place!(p),
            Piece::JumpPad(p) => place!(p),
            Piece::Teleporter(p) => place!(p),
            Piece::Cut(p) => place!(p),
            Piece::Marker(p) => place!(p),
            Piece::Lamp(p) => place!(p),
            Piece::Note(p) => place!(p),
            Piece::Opening(_) => None,
        }
    }

    /// Width, height and depth of a piece that is a box.
    fn box_mut(&mut self) -> Option<[&mut f32; 3]> {
        macro_rules! size {
            ($p:expr) => {
                Some([&mut $p.w, &mut $p.h, &mut $p.d])
            };
        }
        match self {
            Piece::Room(p) => size!(p),
            Piece::Block(p) => size!(p),
            Piece::Ramp(p) => size!(p),
            Piece::Stairs(p) => size!(p),
            Piece::Lift(p) => size!(p),
            Piece::JumpPad(p) => size!(p),
            Piece::Teleporter(p) => size!(p),
            Piece::Cut(p) => size!(p),
            _ => None,
        }
    }

    /// Makes a piece that is a box fill `b`.
    pub(crate) fn set_box(&mut self, b: &Aabb) {
        let (mid, size) = (b.center(), b.size());
        if let Some([x, y, z]) = self.place_mut() {
            (*x, *y, *z) = (round(mid.x), round(b.min.y), round(mid.z));
        }
        if let Some([w, h, d]) = self.box_mut() {
            (*w, *h, *d) = (round(size.x), round(size.y), round(size.z));
        }
    }

    /// Its size along x, y and z, if scaling can change it. An opening has
    /// none across its wall. Markers, lamps and notes have no size.
    pub fn size(&self) -> Option<[f32; 3]> {
        if let Some(size) = self.clone().box_mut() {
            return Some(size.map(|v| *v));
        }
        let around = |points: &[[f32; 3]]| {
            let points = || points.iter().map(|p| Vec3::from(*p));
            let size = points().reduce(Vec3::max)? - points().reduce(Vec3::min)?;
            Some(size.to_array())
        };
        match self {
            Piece::Pillar(p) => Some([p.radius * 2.0, p.h, p.radius * 2.0]),
            Piece::Brush(p) => around(&p.points),
            Piece::Curve(p) => around(&p.points),
            Piece::Opening(o) if o.side.along_z() => Some([o.width, o.height, 0.0]),
            Piece::Opening(o) => Some([0.0, o.height, o.width]),
            _ => None,
        }
    }

    /// It can face any way. The others line up with the axes, and turn by
    /// quarters.
    pub fn turns_freely(&self) -> bool {
        self.position().is_some() && self.clone().box_mut().is_none()
    }

    fn turn(&mut self, t: Turn, degrees: f32, about: [f32; 2]) -> Result<()> {
        if t.quarters.is_none() && !self.turns_freely() {
            bail!(
                "{}: a {} turns by 90 degrees only. For other angles, make it from a brush",
                self.name(),
                self.kind()
            );
        }
        if let Some([x, _, z]) = self.place_mut() {
            (*x, *z) = t.around(*x, *z, about);
        }
        let quarters = t.quarters.unwrap_or(0);
        if quarters % 2 == 1
            && let Some([w, _, d]) = self.box_mut()
        {
            std::mem::swap(w, d);
        }
        let points = |points: &mut [[f32; 3]]| {
            for p in points {
                let (x, z) = t.turn(p[0], p[2]);
                (p[0], p[2]) = (fine(x), fine(z));
            }
        };
        let skins = |skins: &mut [Skin]| {
            for s in skins {
                if let Some(to) = &mut s.to {
                    (to[0], to[2]) = t.turn(to[0], to[2]);
                }
                for way in [&mut s.u, &mut s.v].into_iter().flatten() {
                    (way[0], way[2]) = t.turn(way[0], way[2]);
                }
            }
        };
        let face = |facing: &mut f32| *facing = round((*facing + degrees).rem_euclid(360.0));
        match self {
            Piece::Block(p) => skins(&mut p.skins),
            Piece::Ramp(p) => {
                (0..quarters).for_each(|_| p.up = p.up.turn_right());
                skins(&mut p.skins);
            }
            Piece::Stairs(p) => (0..quarters).for_each(|_| p.up = p.up.turn_right()),
            Piece::Brush(p) => {
                points(&mut p.points);
                skins(&mut p.skins);
            }
            Piece::Curve(p) => points(&mut p.points),
            Piece::Lift(p) => (p.to_x, p.to_z) = t.around(p.to_x, p.to_z, about),
            Piece::JumpPad(p) => (p.to_x, p.to_z) = t.around(p.to_x, p.to_z, about),
            Piece::Marker(p) => face(&mut p.facing),
            Piece::Lamp(p) => face(&mut p.facing),
            // On the next wall. Along the north and south walls an offset
            // counts east, along the others south.
            Piece::Opening(o) => {
                for _ in 0..quarters {
                    if !o.side.along_z() {
                        o.offset = -o.offset;
                    }
                    o.side = o.side.turn_right();
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn scale(&mut self, by: [f32; 3], about: [f32; 3]) {
        let before = self.position();
        if let Some(place) = self.place_mut() {
            for (i, v) in place.into_iter().enumerate() {
                *v = round(about[i] + (*v - about[i]) * by[i]);
            }
        }
        if let Some(size) = self.box_mut() {
            for (i, v) in size.into_iter().enumerate() {
                *v = round(*v * by[i]);
            }
        }
        let points = |points: &mut [[f32; 3]]| {
            for (v, k) in points.iter_mut().flat_map(|p| p.iter_mut().zip(by)) {
                *v = fine(*v * k);
            }
        };
        // The other end of these goes along: the way stays the same.
        let by_place = match (before, self.position()) {
            (Some(a), Some(b)) => [b[0] - a[0], b[1] - a[1], b[2] - a[2]],
            _ => [0.0; 3],
        };
        match self {
            Piece::Pillar(p) => {
                // Round, whichever side is pulled.
                let far = |k: f32| (k.ln()).abs();
                let k = if far(by[0]) >= far(by[2]) {
                    by[0]
                } else {
                    by[2]
                };
                p.radius = round(p.radius * k);
                p.h = round(p.h * by[1]);
            }
            Piece::Brush(p) => points(&mut p.points),
            Piece::Curve(p) => points(&mut p.points),
            Piece::Lift(p) => {
                p.to_x += by_place[0];
                p.to_y += by_place[1];
                p.to_z += by_place[2];
            }
            Piece::JumpPad(p) => {
                p.to_x += by_place[0];
                p.to_y += by_place[1];
                p.to_z += by_place[2];
            }
            Piece::Opening(o) => {
                o.width = round(o.width * if o.side.along_z() { by[0] } else { by[2] });
                o.height = round(o.height * by[1]);
            }
            _ => {}
        }
    }
}

/// The corners that other pieces can be put against. Those of a room are on
/// the middle of its walls, where the walls of two rooms become one.
pub fn corners(level: &Level, piece: &Piece) -> Vec<Vec3> {
    let of = |b: Aabb| {
        (0..8)
            .map(|i| {
                Vec3::new(
                    if i & 1 == 0 { b.min.x } else { b.max.x },
                    if i & 2 == 0 { b.min.y } else { b.max.y },
                    if i & 4 == 0 { b.min.z } else { b.max.z },
                )
            })
            .collect()
    };
    match piece {
        Piece::Room(r) => of(Aabb::footprint(r.x, r.y, r.z, r.w, r.h, r.d)),
        Piece::Brush(b) => b.corners(),
        Piece::Marker(_) | Piece::Lamp(_) | Piece::Note(_) => {
            piece.position().map(Vec3::from).into_iter().collect()
        }
        _ => piece_bounds(level, piece).map_or(Vec::new(), of),
    }
}

/// The point pieces turn about and scale from: the middle of the box around
/// them, at the height of the lowest.
pub fn pivot(level: &Level, names: &[String]) -> Option<Vec3> {
    let mut all: Option<Aabb> = None;
    let mut low = f32::INFINITY;
    for piece in names.iter().filter_map(|n| level.get(n)) {
        let Some(b) = piece_bounds(level, piece) else {
            continue;
        };
        // A room stands on the top of its floor.
        low = low.min(match piece {
            Piece::Room(r) => r.y,
            _ => b.min.y,
        });
        all = Some(all.map_or(b, |a| a.union(&b)));
    }
    let c = all?.center();
    Some(Vec3::new(c.x, low, c.z))
}

/// Whether the piece called `name` is an opening in a room among `names`,
/// and so follows what is done to that room.
pub fn goes_with_room(level: &Level, name: &str, names: &[String]) -> bool {
    matches!(level.get(name), Some(Piece::Opening(o)) if names.contains(&o.room))
}

/// Turns pieces clockwise, seen from above.
pub(crate) fn rotate(
    level: &mut Level,
    names: &[String],
    degrees: f32,
    about: Option<[f32; 2]>,
) -> Result<()> {
    if !degrees.is_finite() {
        bail!("degrees must be a number");
    }
    let Some(middle) = pivot(level, names) else {
        return Ok(());
    };
    let about = about.unwrap_or([middle.x, middle.z]);
    let t = Turn::new(degrees);
    for name in names {
        if goes_with_room(level, name, names) {
            continue;
        }
        let Some(i) = level.find(name) else { continue };
        if let Piece::Opening(o) = &level.pieces[i] {
            bail!("{name}: an opening turns with its room, {:?}", o.room);
        }
        level.pieces[i].turn(t, degrees, about)?;
        if matches!(level.pieces[i], Piece::Room(_)) {
            for p in &mut level.pieces {
                if matches!(p, Piece::Opening(o) if o.room == *name) {
                    p.turn_opening(t)?;
                }
            }
        }
    }
    Ok(())
}

impl Piece {
    fn turn_opening(&mut self, t: Turn) -> Result<()> {
        // It has no place of its own to turn about.
        self.turn(t, 0.0, [0.0; 2])
    }
}

/// Makes pieces larger or smaller along x, y and z.
pub(crate) fn scale(
    level: &mut Level,
    names: &[String],
    by: [f32; 3],
    about: Option<[f32; 3]>,
) -> Result<()> {
    if by.iter().any(|k| !k.is_finite() || *k <= 0.0) {
        bail!("by must be three numbers above 0, such as [2, 1, 1] for twice as wide");
    }
    let Some(middle) = pivot(level, names) else {
        return Ok(());
    };
    let about = about.unwrap_or(middle.to_array());
    for name in names {
        if goes_with_room(level, name, names) {
            continue;
        }
        let Some(i) = level.find(name) else { continue };
        level.pieces[i].scale(by, about);
        if matches!(level.pieces[i], Piece::Room(_)) {
            for p in &mut level.pieces {
                // Doors keep their size, and their share of the wall.
                if let Piece::Opening(o) = p
                    && o.room == *name
                {
                    o.offset = round(o.offset * if o.side.along_z() { by[0] } else { by[2] });
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Command, apply};
    use crate::geom::opening_box;
    use crate::level::{Block, Brush, Dir, Marker, Opening, Preset, Ramp, Room};

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|n| n.to_string()).collect()
    }

    fn turned(level: &mut Level, list: &[&str], degrees: f32) -> Result<()> {
        let names = names(list);
        let about = None;
        apply(
            level,
            &Command::Rotate {
                names,
                degrees,
                about,
            },
        )
        .map(|_| ())
    }

    fn room_with_doors() -> Level {
        let mut level = Level::new("t", Preset::Fps);
        level.pieces.push(Piece::Room(Room {
            name: "hall".into(),
            x: 3.0,
            z: -2.0,
            w: 10.0,
            d: 6.0,
            ..Room::default()
        }));
        for (side, offset) in [
            (Dir::North, 2.0),
            (Dir::East, 1.0),
            (Dir::South, -3.0),
            (Dir::West, -1.5),
        ] {
            level.pieces.push(Piece::Opening(Opening {
                name: side.name().into(),
                room: "hall".into(),
                side,
                offset,
                ..Opening::default()
            }));
        }
        level
    }

    #[test]
    fn the_doors_of_a_room_turn_with_it() {
        let mut level = room_with_doors();
        let doors = |level: &Level| -> Vec<Vec3> {
            let room = level.room("hall").unwrap();
            let of = |p: &Piece| match p {
                Piece::Opening(o) => Some(opening_box(room, o).center()),
                _ => None,
            };
            level.pieces.iter().filter_map(of).collect()
        };
        let before = doors(&level);
        turned(&mut level, &["hall"], 90.0).unwrap();
        let room = level.room("hall").unwrap();
        assert_eq!((room.x, room.z, room.w, room.d), (3.0, -2.0, 6.0, 10.0));
        for (a, b) in before.iter().zip(doors(&level)) {
            // A quarter turn clockwise takes north to east.
            let want = Vec3::new(3.0 - (a.z + 2.0), a.y, -2.0 + (a.x - 3.0));
            assert!(want.distance(b) < 1e-3, "{a} went to {b}, not {want}");
        }
        for _ in 0..3 {
            turned(&mut level, &["hall"], 90.0).unwrap();
        }
        assert_eq!(level, room_with_doors(), "four quarters are a whole turn");
    }

    #[test]
    fn boxes_turn_by_quarters_and_brushes_by_any_angle() {
        let mut level = Level::new("t", Preset::Fps);
        level.pieces.push(Piece::Ramp(Ramp {
            name: "ramp".into(),
            ..Ramp::default()
        }));
        level.pieces.push(Piece::Brush(Brush {
            name: "brush".into(),
            ..Brush::default()
        }));
        level.pieces.push(Piece::Marker(Marker {
            name: "start".into(),
            facing: 350.0,
            ..Marker::default()
        }));
        let e = turned(&mut level, &["ramp"], 45.0).unwrap_err();
        assert!(format!("{e:#}").contains("90 degrees only"), "{e:#}");
        turned(&mut level, &["ramp"], -90.0).unwrap();
        let Some(Piece::Ramp(r)) = level.get("ramp") else {
            panic!()
        };
        assert_eq!((r.up, r.w, r.d), (Dir::West, 4.0, 2.0));
        turned(&mut level, &["brush"], 45.0).unwrap();
        let size = level.get("brush").unwrap().size().unwrap();
        assert!((size[0] - 8f32.sqrt()).abs() < 1e-3, "{size:?}");
        turned(&mut level, &["start"], 15.0).unwrap();
        let Some(Piece::Marker(m)) = level.get("start") else {
            panic!()
        };
        assert_eq!(m.facing, 5.0);
    }

    #[test]
    fn pieces_scale_from_the_middle_of_their_bottom() {
        let mut level = Level::new("t", Preset::Fps);
        for (name, x) in [("a", 0.0), ("b", 4.0)] {
            level.pieces.push(Piece::Block(Block {
                name: name.into(),
                x,
                y: 1.0,
                ..Block::default()
            }));
        }
        let scale = |names, by| Command::Scale {
            names,
            by,
            about: None,
        };
        apply(&mut level, &scale(names(&["a"]), [2.0, 3.0, 1.0])).unwrap();
        let a = level.get("a").unwrap();
        assert_eq!(
            a.position(),
            Some([0.0, 1.0, 0.0]),
            "it stands where it did"
        );
        assert_eq!(a.size(), Some([2.0, 3.0, 1.0]));
        assert!(apply(&mut level, &scale(names(&["a"]), [0.0, 1.0, 1.0])).is_err());
        // Two together also move apart.
        apply(&mut level, &scale(names(&["a", "b"]), [2.0, 1.0, 1.0])).unwrap();
        let apart = |n: &str| level.get(n).unwrap().position().unwrap()[0];
        assert_eq!(apart("b") - apart("a"), 8.0);
    }

    #[test]
    fn doors_chosen_together_with_their_room_do_not_slide_or_double() {
        let mut level = room_with_doors();
        let both = names(&["hall", "north"]);
        let by = [2.0, 0.0, 0.0];
        let of = |level: &Level, name: &str| match level.get(name) {
            Some(Piece::Opening(o)) => o.offset,
            _ => panic!("{name} is a door"),
        };
        let names = both.clone();
        apply(&mut level, &Command::Move { names, by }).unwrap();
        assert_eq!(of(&level, "north"), 2.0);
        let before = level.pieces.len();
        apply(&mut level, &Command::Duplicate { names: both, by }).unwrap();
        assert_eq!(level.pieces.len(), before + 5, "a room and its four doors");
    }
}

//! The floors (storeys) of a level, and which pieces are on each.
//!
//! A floor is a name and a height. Pieces do not say which floor they are
//! on: it follows from their height, so a piece moved up is on the next
//! floor by itself. A level that lists no floors gets them from its rooms.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::geom::{Built, Part, SLAB, Solid};
use crate::level::{Level, Piece, Room};

/// One storey of a level.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Floor {
    pub name: String,
    /// Height of the floor's top, as in the `y` of its rooms.
    pub y: f32,
}

/// A piece this far under a floor still counts as on it.
const UNDER: f32 = 0.3;
/// A block thicker than this is no slab.
const THICKEST: f32 = 1.0;
/// Heights this close to each other are the same.
const LEVEL_WITH: f32 = 0.05;
/// Floors are at least this far apart.
pub const LEAST_APART: f32 = 0.5;
/// Rooms this much higher than the floor below start a floor of their own,
/// in a level that lists none. Less is a ledge or a platform.
const STOREY: f32 = 2.0;

/// The floors of a level, lowest first. There is always at least one.
#[derive(Debug, Clone, PartialEq)]
pub struct Floors(Vec<Floor>);

impl Floors {
    /// The floors the level lists, or else the ones its rooms make.
    pub fn of(level: &Level) -> Self {
        let mut list = level.floors.clone();
        if list.is_empty() {
            list = found(level);
        }
        list.sort_by(|a, b| a.y.total_cmp(&b.y));
        Self(list)
    }

    pub fn list(&self) -> &[Floor] {
        &self.0
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        self.0.iter().position(|f| f.name == name)
    }

    /// The floor that something at height `y` is on.
    pub fn at(&self, y: f32) -> usize {
        self.0.iter().rposition(|f| f.y <= y + UNDER).unwrap_or(0)
    }

    /// The floor `piece` is on. An opening is on its room's floor, and a cut
    /// on the one it goes through. A slab whose top is level with a floor,
    /// such as a bridge, is a part of that floor.
    pub fn of_piece(&self, level: &Level, piece: &Piece) -> usize {
        if let Piece::Block(b) = piece
            && b.h <= THICKEST
            && let Some(f) = self
                .0
                .iter()
                .rposition(|f| (f.y - b.y - b.h).abs() <= LEVEL_WITH)
        {
            return f;
        }
        let y = match piece {
            Piece::Opening(o) => level.room(&o.room).map(|r| r.y),
            Piece::Cut(c) => Some(c.y + c.h / 2.0),
            p => p.position().map(|p| p[1]),
        };
        y.map_or(0, |y| self.at(y))
    }

    /// The floor whose plan shows `solid`. A ceiling is not in the plan of
    /// its own room, which it would hide, but is a surface of the floor
    /// above, if there is one at that height. The one of a tall room, higher
    /// up, would hide what is in the room there.
    pub fn of_solid(&self, level: &Level, solid: &Solid) -> Option<usize> {
        let own = self.of_piece(level, &level.pieces[solid.piece]);
        if solid.part != Part::Ceiling {
            return Some(own);
        }
        let top = solid.shape.bounds().max.y;
        let above = self.at(top);
        (above != own && top - self.0[above].y < LEAST_APART).then_some(above)
    }

    /// Stairs and ramps on the floor below `floor` that lead up to it.
    pub fn ways_down<'a>(
        &'a self,
        level: &'a Level,
        floor: usize,
    ) -> impl Iterator<Item = &'a Piece> {
        level.pieces.iter().filter(move |p| {
            floor > 0
                && self.of_piece(level, p) == floor - 1
                && self.way_up(p).is_some_and(|to| to == floor)
        })
    }

    /// The floor that stairs, a ramp or a lift lead up to, if they reach one.
    pub fn way_up(&self, piece: &Piece) -> Option<usize> {
        let (bottom, top) = match piece {
            Piece::Stairs(s) => (s.y, s.y + s.h),
            Piece::Ramp(r) => (r.y, r.y + r.h),
            Piece::Lift(l) => (l.y + l.h, l.to_y + l.h),
            _ => return None,
        };
        let to = self.at(top);
        (to > self.at(bottom) && top - self.0[to].y < LEAST_APART).then_some(to)
    }

    /// How high something put at (x, z) on `floor` stands: on the highest
    /// thing there, below `limit` and the next floor.
    pub fn ground(&self, built: &Built, floor: usize, x: f32, z: f32, limit: f32) -> f32 {
        let y = self.0[floor].y;
        let below = self
            .0
            .get(floor + 1)
            .map_or(limit, |next| limit.min(next.y - LEAST_APART));
        built
            .solids
            .iter()
            .filter(|s| s.role.collides() && s.part != Part::Ceiling)
            .filter_map(|s| s.shape.top_at(x, z))
            .filter(|&top| top <= below + 0.01)
            .fold(y, f32::max)
    }

    /// The height for a new floor on top: over the highest room there.
    pub fn next_up(&self, level: &Level) -> f32 {
        let top = self.0.len() - 1;
        let base = self.0[top].y;
        let roof = rooms(level)
            .filter(|r| self.at(r.y) == top)
            .map(|r| r.y + r.h)
            .reduce(f32::max)
            .unwrap_or(base + Room::default().h);
        round(roof.max(base + LEAST_APART) + SLAB)
    }

    /// The height for a new floor under the lowest.
    pub fn next_down(&self) -> f32 {
        round(self.0[0].y - Room::default().h - SLAB)
    }

    /// A name for a new floor at `y` that no floor has yet.
    pub fn new_name(&self, y: f32) -> String {
        let base = if y < self.0[0].y { "Basement" } else { "Upper" };
        free_name(&self.0, base)
    }
}

/// Heights in whole millimetres, so files do not fill up with 3.6999998.
pub(crate) fn round(y: f32) -> f32 {
    (y * 1000.0).round() / 1000.0
}

fn rooms(level: &Level) -> impl Iterator<Item = &Room> {
    level.pieces.iter().filter_map(|p| match p {
        Piece::Room(r) => Some(r),
        _ => None,
    })
}

fn free_name(taken: &[Floor], base: &str) -> String {
    std::iter::once(base.to_string())
        .chain((2..).map(|n| format!("{base} {n}")))
        .find(|n| taken.iter().all(|f| f.name != *n))
        .expect("there is always another number")
}

/// Floors from the heights of the rooms.
fn found(level: &Level) -> Vec<Floor> {
    let mut heights: Vec<f32> = rooms(level).map(|r| r.y).collect();
    heights.sort_by(f32::total_cmp);
    let mut storeys: Vec<f32> = Vec::new();
    for y in heights {
        if storeys.last().is_none_or(|last| y - last >= STOREY) {
            storeys.push(y);
        }
    }
    if storeys.is_empty() {
        storeys.push(0.0);
    }
    // The ground floor is the one nearest to height 0.
    let ground = (0..storeys.len())
        .min_by(|&a, &b| storeys[a].abs().total_cmp(&storeys[b].abs()))
        .unwrap_or(0);
    let mut out = vec![Floor {
        name: "Ground".into(),
        y: storeys[ground],
    }];
    let mut add = |base, y| {
        let name = free_name(&out, base);
        out.push(Floor { name, y });
    };
    for &y in &storeys[ground + 1..] {
        add("Upper", y);
    }
    for &y in storeys[..ground].iter().rev() {
        add("Basement", y);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Command, apply};
    use crate::level::{Block, Cut, Opening, Preset, Stairs};

    fn room(name: &str, y: f32) -> Piece {
        Piece::Room(Room {
            name: name.into(),
            y,
            w: 12.0,
            d: 10.0,
            ..Room::default()
        })
    }

    fn level(rooms: &[(&str, f32)]) -> Level {
        let mut level = Level::new("floors", Preset::Fps);
        level.pieces = rooms.iter().map(|(n, y)| room(n, *y)).collect();
        level
    }

    fn names(level: &Level) -> Vec<String> {
        let floors = Floors::of(level);
        floors.list().iter().map(|f| f.name.clone()).collect()
    }

    #[test]
    fn rooms_a_storey_apart_make_floors_and_a_ledge_does_not() {
        let l = level(&[
            ("a", 0.0),
            ("ledge", 0.5),
            ("b", 3.7),
            ("c", 7.4),
            ("d", -3.7),
        ]);
        assert_eq!(names(&l), ["Basement", "Ground", "Upper", "Upper 2"]);
        assert_eq!(names(&level(&[])), ["Ground"]);
    }

    #[test]
    fn a_piece_is_on_the_floor_its_height_says() {
        let mut l = level(&[("down", 0.0), ("up", 3.7)]);
        let floors = Floors::of(&l);
        let block = |y| {
            Piece::Block(Block {
                y,
                ..Block::default()
            })
        };
        assert_eq!(floors.of_piece(&l, &block(2.5)), 0);
        assert_eq!(floors.of_piece(&l, &block(3.7)), 1);
        assert_eq!(floors.of_piece(&l, &block(-5.0)), 0);
        let well = Piece::Cut(Cut {
            y: 3.2,
            h: 1.0,
            ..Cut::default()
        });
        assert_eq!(floors.of_piece(&l, &well), 1, "a stairwell is in the floor");
        let door = Piece::Opening(Opening {
            room: "up".into(),
            ..Opening::default()
        });
        assert_eq!(floors.of_piece(&l, &door), 1);
        l.pieces.push(Piece::Stairs(Stairs {
            name: "st".into(),
            h: 3.7,
            ..Stairs::default()
        }));
        assert_eq!(floors.way_up(l.get("st").unwrap()), Some(1));
        assert_eq!(floors.ways_down(&l, 1).count(), 1);
        assert_eq!(floors.ways_down(&l, 0).count(), 0);
    }

    #[test]
    fn a_new_floor_goes_over_the_highest_room_and_keeps_the_ones_found() {
        let mut l = level(&[("down", 0.0)]);
        if let Piece::Room(r) = &mut l.pieces[0] {
            r.h = 6.0;
        }
        let add = |y| Command::AddFloor {
            name: String::new(),
            y,
        };
        apply(&mut l, &add(None)).unwrap();
        apply(&mut l, &add(Some(-4.0))).unwrap();
        let floors = Floors::of(&l);
        let got: Vec<_> = floors
            .list()
            .iter()
            .map(|f| (f.name.as_str(), f.y))
            .collect();
        assert_eq!(got, [("Basement", -4.0), ("Ground", 0.0), ("Upper", 6.2)]);
        let again = Level::from_json(&l.to_json()).unwrap();
        assert_eq!(again, l, "floors are saved with the level");
        assert!(apply(&mut l, &add(Some(6.4))).is_err(), "too close");
    }

    #[test]
    fn a_floor_takes_its_pieces_along_when_its_height_changes() {
        let mut l = level(&[("down", 0.0), ("up", 3.7)]);
        apply(
            &mut l,
            &Command::SetFloor {
                name: "Upper".into(),
                to: Some("Attic".into()),
                y: Some(4.5),
            },
        )
        .unwrap();
        assert_eq!(names(&l), ["Ground", "Attic"]);
        assert_eq!(l.room("up").unwrap().y, 4.5);
        assert_eq!(l.room("down").unwrap().y, 0.0);
    }

    #[test]
    fn removing_a_floor_keeps_its_pieces_and_the_last_one_stays() {
        let mut l = level(&[("down", 0.0), ("up", 3.7)]);
        let remove = |name: &str| Command::RemoveFloor { name: name.into() };
        apply(&mut l, &remove("Upper")).unwrap();
        assert_eq!(names(&l), ["Ground"]);
        assert_eq!(l.pieces.len(), 2);
        assert!(apply(&mut l, &remove("Ground")).is_err());
        assert!(apply(&mut l, &remove("Upper")).is_err());
    }

    #[test]
    fn new_things_stand_on_the_floor_and_not_on_the_ceiling() {
        let mut l = level(&[("down", 0.0), ("up", 3.7)]);
        for p in &mut l.pieces {
            if let Piece::Room(r) = p {
                r.ceiling = true;
            }
        }
        let floors = Floors::of(&l);
        let built = crate::build(&l);
        let at = |floor| floors.ground(&built, floor, 1.0, 1.0, f32::INFINITY);
        assert_eq!((at(0), at(1)), (0.0, 3.7));
    }

    #[test]
    fn a_bridge_level_with_a_floor_is_a_part_of_it() {
        let l = level(&[("down", 0.0), ("up", 6.0)]);
        let floors = Floors::of(&l);
        let block = |y, h| {
            Piece::Block(Block {
                y,
                h,
                ..Block::default()
            })
        };
        assert_eq!(floors.of_piece(&l, &block(5.6, 0.4)), 1);
        assert_eq!(floors.of_piece(&l, &block(3.0, 3.0)), 0, "a tower is not");
        assert_eq!(floors.of_piece(&l, &block(5.0, 0.4)), 0);
        assert_eq!(floors.of_piece(&l, &block(6.0, 0.4)), 1);
    }

    #[test]
    fn the_ceiling_of_a_tall_room_does_not_hide_the_plan_of_the_floor_above() {
        let mut l = level(&[("tall", 0.0), ("low", 0.0), ("up", 4.0)]);
        for p in &mut l.pieces {
            if let Piece::Room(r) = p {
                r.ceiling = true;
                r.h = if r.name == "tall" { 8.0 } else { 3.6 };
                r.x = if r.name == "tall" { 20.0 } else { 0.0 };
            }
        }
        let floors = Floors::of(&l);
        let built = crate::geom::build(&l);
        let shown = |name: &str| {
            let of = |s: &&Solid| s.part == Part::Ceiling && l.pieces[s.piece].name() == name;
            let s = built.solids.iter().find(of).expect("it has a ceiling");
            floors.of_solid(&l, s)
        };
        assert_eq!(shown("tall"), None);
        assert_eq!(shown("low"), Some(1));
    }
}

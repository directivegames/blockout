//! Ready-made groups: one command that adds the pieces that belong together,
//! such as stairs with the hole over them. What comes out are ordinary
//! pieces, to change one by one.

use anyhow::{Result, bail};
use glam::Vec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::geom::SLAB;
use crate::level::{
    Block, Brush, Cut, Dir, Lamp, Level, Opening, Piece, Role, Room, Stairs, Teleporter,
};

/// Pieces to add together. `kind` says which.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Group {
    Stairway(Stairway),
    Railing(Railing),
    Torch(Torch),
    Portals(Portals),
    Adjoin(Adjoin),
}

impl Group {
    /// The name asked for. Its parts start with it.
    pub fn name(&self) -> &str {
        match self {
            Group::Stairway(g) => &g.name,
            Group::Railing(g) => &g.name,
            Group::Torch(g) => &g.name,
            Group::Portals(g) => &g.name,
            Group::Adjoin(g) => &g.name,
        }
    }

    /// Counts its place from the middle of the floor of `room`, at `by`.
    pub(crate) fn put_in(&mut self, room: &str, by: [f32; 3]) {
        let [x, y, z] = by;
        match self {
            Group::Stairway(g) => {
                g.x += x;
                g.y += y;
                g.z += z;
                g.to_y += y;
            }
            Group::Railing(g) => {
                for p in &mut g.points {
                    *p = [p[0] + x, p[1] + y, p[2] + z];
                }
            }
            Group::Torch(g) => g.room = room.into(),
            Group::Portals(g) => {
                for p in [&mut g.a, &mut g.b] {
                    if p.room.is_empty() {
                        p.room = room.into();
                    }
                }
            }
            Group::Adjoin(g) => g.room = room.into(),
        }
    }
}

/// Stairs up to the next storey, with the hole through the ceiling and the
/// floor over them, and rails around the hole up there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Stairway {
    pub name: String,
    /// Centre of the stairs, east-west.
    pub x: f32,
    /// Height of the lower floor.
    pub y: f32,
    /// Centre of the stairs, north-south.
    pub z: f32,
    /// Height of the upper floor.
    pub to_y: f32,
    /// The direction it climbs toward.
    pub up: Dir,
    /// How wide the steps are.
    pub width: f32,
    /// How long it is on the ground. 0 works it out: 1.5 times its height.
    pub length: f32,
    /// Put rails around the hole.
    pub rails: bool,
}

impl Default for Stairway {
    fn default() -> Self {
        Self {
            name: String::new(),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            to_y: 4.0,
            up: Dir::North,
            width: 2.0,
            length: 0.0,
            rails: true,
        }
    }
}

/// A railing or a row of bars along points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Railing {
    pub name: String,
    /// The corners it goes along, as [x, y, z] of its bottom. It may climb.
    pub points: Vec<[f32; 3]>,
    /// How high it is. Players get over anything lower than their jump.
    pub h: f32,
    pub thick: f32,
    /// 0: one solid rail. More: bars this far apart, with a rail on top.
    pub bars: f32,
}

impl Default for Railing {
    fn default() -> Self {
        Self {
            name: String::new(),
            points: Vec::new(),
            h: 1.0,
            thick: 0.1,
            bars: 0.0,
        }
    }
}

/// A torch on a wall of a room: a small block, and a lamp in front of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Torch {
    pub name: String,
    pub room: String,
    pub side: Dir,
    /// Along the wall from its middle, toward east or south.
    pub offset: f32,
    /// Height over the floor of the room.
    pub height: f32,
    /// Red, green and blue of its light, from 0 to 1.
    pub color: [f32; 3],
    /// As the `power` of a lamp.
    pub power: f32,
}

impl Default for Torch {
    fn default() -> Self {
        Self {
            name: String::new(),
            room: String::new(),
            side: Dir::North,
            offset: 0.0,
            height: 2.2,
            color: [1.0, 0.75, 0.45],
            power: 5.0,
        }
    }
}

/// Two teleporters that lead to each other. The player comes out in front.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Portals {
    pub name: String,
    pub a: Portal,
    pub b: Portal,
}

/// A new room that shares a wall with another one, on the same height, with a
/// door between them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Adjoin {
    /// The name of the new room.
    pub name: String,
    /// The room it is built beside.
    pub room: String,
    /// The side of that room it is on.
    pub side: Dir,
    /// How far its middle is from the middle of that wall, toward east or
    /// south.
    pub offset: f32,
    /// Size east-west.
    pub w: f32,
    /// Size north-south.
    pub d: f32,
    /// Wall height. 0: as the other room.
    pub h: f32,
    /// As the other room, if not given.
    pub ceiling: Option<bool>,
    /// How wide the door is. 0: no door.
    pub door: f32,
    pub door_height: f32,
}

impl Default for Adjoin {
    fn default() -> Self {
        let door = Opening::default();
        Self {
            name: String::new(),
            room: String::new(),
            side: Dir::East,
            offset: 0.0,
            w: 8.0,
            d: 8.0,
            h: 0.0,
            ceiling: None,
            door: door.width,
            door_height: door.height,
        }
    }
}

/// One end of a pair of portals.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Portal {
    /// A room to count x, y and z from: the middle of its floor.
    pub room: String,
    pub x: f32,
    /// Height of the floor it stands on.
    pub y: f32,
    pub z: f32,
    /// The side the player goes in and comes out at.
    pub front: Dir,
}

impl Default for Portal {
    fn default() -> Self {
        Self {
            room: String::new(),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            front: Dir::South,
        }
    }
}

impl Group {
    pub fn kind(&self) -> &'static str {
        match self {
            Group::Stairway(_) => "stairway",
            Group::Railing(_) => "railing",
            Group::Torch(_) => "torch",
            Group::Portals(_) => "portals",
            Group::Adjoin(_) => "adjoin",
        }
    }

    /// The pieces, named after the group.
    pub fn pieces(&self, level: &Level) -> Result<Vec<Piece>> {
        let name = self.name();
        // Free for every piece of the group.
        let taken = |n: &str| {
            level.pieces.iter().any(|p| {
                let rest = p.name().strip_prefix(n);
                rest.is_some_and(|r| r.is_empty() || r.starts_with('_'))
            })
        };
        let name = if name.is_empty() {
            (1..)
                .map(|i| format!("{}_{i}", self.kind()))
                .find(|n| !taken(n))
                .expect("there is always another number")
        } else {
            name.to_string()
        };
        match self {
            Group::Stairway(g) => g.pieces(level, &name),
            Group::Railing(g) => g.pieces(&name),
            Group::Torch(g) => g.pieces(level, &name),
            Group::Portals(g) => g.pieces(level, &name),
            Group::Adjoin(g) => g.pieces(level, &name),
        }
    }
}

/// The way `dir` points, on the ground.
fn toward(dir: Dir) -> Vec3 {
    let (x, z) = dir.vector();
    Vec3::new(x, 0.0, z)
}

impl Stairway {
    fn pieces(&self, level: &Level, name: &str) -> Result<Vec<Piece>> {
        let rise = self.to_y - self.y;
        if rise < 0.5 {
            bail!(
                "{name}: to_y ({}) must be at least 0.5 higher than y ({}): it is the height of \
                 the upper floor",
                self.to_y,
                self.y
            );
        }
        let length = match self.length {
            l if l > 0.0 => l,
            _ => rise * 1.5,
        };
        let mid = Vec3::new(self.x, self.y, self.z);
        let up = toward(self.up);
        let side = toward(self.up.turn_right());
        // Sizes along the way up and across it, as w and d.
        let size = |along: f32, across: f32| match self.up.along_z() {
            true => (across, along),
            false => (along, across),
        };
        let (w, d) = size(length, self.width);
        let mut out = vec![Piece::Stairs(Stairs {
            name: name.into(),
            x: self.x,
            y: self.y,
            z: self.z,
            w,
            h: rise,
            d,
            up: self.up,
            ..Stairs::default()
        })];

        // The hole, from the lowest slab over the stairs to the upper floor.
        let ceiling = level
            .pieces
            .iter()
            .filter_map(|p| match p {
                Piece::Room(r) if r.ceiling && over(r, mid) => Some(r.y + r.h),
                _ => None,
            })
            .filter(|c| *c > self.y + 0.5 && *c < self.to_y)
            .fold(self.to_y - SLAB * 2.0, f32::min);
        let p = &level.player;
        // Where the head would touch it, with room for the body.
        let free = (ceiling - p.height - self.y) / rise * length - p.radius - 0.3;
        let from = free.clamp(0.0, length);
        let long = length - from;
        let center = mid + up * (from + long / 2.0 - length / 2.0);
        let (w, d) = size(long, self.width);
        out.push(Piece::Cut(Cut {
            name: format!("{name}_hole"),
            x: center.x,
            y: ceiling - 0.05,
            z: center.z,
            w,
            h: self.to_y - ceiling + 0.1,
            d,
        }));

        if self.rails {
            let thick = 0.1;
            let edge = self.width / 2.0 + thick / 2.0;
            let mut rail = |end: &str, at: Vec3, along: f32, across: f32| {
                let (w, d) = size(along, across);
                out.push(Piece::Block(Block {
                    name: format!("{name}_{end}"),
                    x: at.x,
                    y: self.to_y,
                    z: at.z,
                    w,
                    h: 1.0,
                    d,
                    role: Role::Wall,
                    ..Block::default()
                }));
            };
            rail("rail_right", center + side * edge, long, thick);
            rail("rail_left", center - side * edge, long, thick);
            let back = center - up * (long / 2.0 + thick / 2.0);
            rail("rail_back", back, thick, self.width + thick * 2.0);
        }
        Ok(tidy(out))
    }
}

fn over(r: &Room, p: Vec3) -> bool {
    (p.x - r.x).abs() < r.w / 2.0 && (p.z - r.z).abs() < r.d / 2.0
}

impl Railing {
    fn pieces(&self, name: &str) -> Result<Vec<Piece>> {
        if self.points.len() < 2 {
            bail!("{name}: points must be 2 or more places, as [[x, y, z], [x, y, z]]");
        }
        if !(self.h > 0.0 && self.thick > 0.0 && self.bars >= 0.0) {
            bail!("{name}: h and thick must be more than 0, and bars 0 or more");
        }
        let mut out = Vec::new();
        for (i, ends) in self.points.windows(2).enumerate() {
            let (a, b) = (Vec3::from(ends[0]), Vec3::from(ends[1]));
            let far = (b - a).with_y(0.0).length();
            if far < 0.05 {
                bail!(
                    "{name}: points {} and {} are in the same place",
                    i + 1,
                    i + 2
                );
            }
            let part = if self.points.len() > 2 {
                format!("{name}_{}", i + 1)
            } else {
                name.to_string()
            };
            if self.bars <= 0.0 {
                out.push(self.beam(part, a, b, self.h));
                continue;
            }
            let bars = (far / self.bars).round().max(1.0) as usize;
            // The next stretch starts with the bar this one ends at.
            let last = i + 2 == self.points.len();
            for k in 0..bars + usize::from(last) {
                let at = a.lerp(b, k as f32 / bars as f32);
                out.push(Piece::Block(Block {
                    name: format!("{part}_bar_{}", k + 1),
                    x: at.x,
                    y: at.y,
                    z: at.z,
                    w: self.thick,
                    h: self.h - self.thick,
                    d: self.thick,
                    role: Role::Wall,
                    ..Block::default()
                }));
            }
            let up = Vec3::Y * (self.h - self.thick);
            out.push(self.beam(format!("{part}_top"), a + up, b + up, self.thick));
        }
        Ok(tidy(out))
    }

    /// One stretch, `h` high: a block if it can be, or else a brush.
    fn beam(&self, name: String, a: Vec3, b: Vec3, h: f32) -> Piece {
        let mid = (a + b) / 2.0;
        let d = b - a;
        let half = self.thick / 2.0;
        // As far past the ends as it is wide, so corners are closed.
        if d.y.abs() < 0.001 && (d.x.abs() < 0.001 || d.z.abs() < 0.001) {
            return Piece::Block(Block {
                name,
                x: mid.x,
                y: mid.y,
                z: mid.z,
                w: d.x.abs() + self.thick,
                h,
                d: d.z.abs() + self.thick,
                role: Role::Wall,
                ..Block::default()
            });
        }
        let along = d.with_y(0.0).normalize();
        let side = Vec3::new(-along.z, 0.0, along.x) * half;
        let mut points = Vec::new();
        for end in [a - along * half, b + along * half] {
            for s in [side, -side] {
                for up in [0.0, h] {
                    points.push((end + s + Vec3::Y * up - mid).to_array());
                }
            }
        }
        Piece::Brush(Brush {
            name,
            x: mid.x,
            y: mid.y,
            z: mid.z,
            points,
            role: Role::Wall,
            ..Brush::default()
        })
    }
}

impl Torch {
    fn pieces(&self, level: &Level, name: &str) -> Result<Vec<Piece>> {
        let Some(r) = level.room(&self.room) else {
            bail!("{name}: no room is named {:?}", self.room);
        };
        let out = toward(self.side);
        let (deep, along) = match self.side.along_z() {
            true => (r.d / 2.0, Vec3::X),
            false => (r.w / 2.0, Vec3::Z),
        };
        let wall = Vec3::new(r.x, r.y + self.height, r.z)
            + along * self.offset
            + out * (deep - r.wall / 2.0);
        let at = wall - out * 0.1;
        let light = wall - out * 0.4;
        Ok(tidy(vec![
            Piece::Block(Block {
                name: name.into(),
                x: at.x,
                y: at.y - 0.2,
                z: at.z,
                w: 0.2,
                h: 0.4,
                d: 0.2,
                role: Role::Deco,
                ..Block::default()
            }),
            Piece::Lamp(Lamp {
                name: format!("{name}_light"),
                x: light.x,
                y: light.y + 0.2,
                z: light.z,
                color: self.color,
                power: self.power,
                ..Lamp::default()
            }),
        ]))
    }
}

impl Portal {
    fn placed(&self, level: &Level, name: &str) -> Result<Self> {
        let mut out = self.clone();
        if !self.room.is_empty() {
            let Some(r) = level.room(&self.room) else {
                bail!("{name}: no room is named {:?}", self.room);
            };
            out.x += r.x;
            out.y += r.y;
            out.z += r.z;
        }
        Ok(out)
    }
}

impl Adjoin {
    fn pieces(&self, level: &Level, name: &str) -> Result<Vec<Piece>> {
        let Some(r) = level.room(&self.room) else {
            bail!(
                "{name}: no room is named {:?}: room is the one to build it beside",
                self.room
            );
        };
        // Along the shared wall and out from it: half sizes and places.
        let along_x = self.side.along_z();
        let (here, there) = match along_x {
            true => (r.w / 2.0, self.w / 2.0),
            false => (r.d / 2.0, self.d / 2.0),
        };
        let deep = match along_x {
            true => (r.d + self.d) / 2.0,
            false => (r.w + self.w) / 2.0,
        };
        // The stretch of wall that both rooms have.
        let from = (-here).max(self.offset - there);
        let to = here.min(self.offset + there);
        let need = self.door + r.wall * 2.0;
        if to - from < need.max(0.1) {
            bail!(
                "{name}: it shares only {:.2} m of the {} wall of {}, and the door needs {need:.2}: \
                 use a smaller offset",
                (to - from).max(0.0),
                self.side.name(),
                r.name
            );
        }
        let along = if along_x { Vec3::X } else { Vec3::Z };
        let at = Vec3::new(r.x, r.y, r.z) + toward(self.side) * deep + along * self.offset;
        let h = if self.h > 0.0 { self.h } else { r.h };
        let room = Room {
            name: name.into(),
            x: at.x,
            y: at.y,
            z: at.z,
            w: self.w,
            d: self.d,
            h,
            ceiling: self.ceiling.unwrap_or(r.ceiling),
            ..Room::default()
        };
        for other in level.pieces.iter().filter_map(|p| match p {
            Piece::Room(o) if o.name != r.name && o.walls => Some(o),
            _ => None,
        }) {
            let over = |a: f32, wa: f32, b: f32, wb: f32| (wa + wb) / 2.0 - (a - b).abs();
            let (x, z) = (
                over(room.x, room.w, other.x, other.w),
                over(room.z, room.d, other.z, other.d),
            );
            let high = (room.y + h).min(other.y + other.h) - room.y.max(other.y);
            if x > 0.05 && z > 0.05 && high > 0.05 {
                bail!(
                    "{name}: there it runs {:.2} m into {}: change its size, offset or side",
                    x.min(z),
                    other.name
                );
            }
        }
        let mut out = vec![Piece::Room(room)];
        if self.door > 0.0 {
            out.push(Piece::Opening(Opening {
                name: format!("{name}_door"),
                room: r.name.clone(),
                side: self.side,
                offset: (from + to) / 2.0,
                width: self.door,
                height: self.door_height,
                ..Opening::default()
            }));
        }
        Ok(tidy(out))
    }
}

impl Portals {
    fn pieces(&self, level: &Level, name: &str) -> Result<Vec<Piece>> {
        let (a, b) = (self.a.placed(level, name)?, self.b.placed(level, name)?);
        let one = |end: &str, here: &Portal, there: &Portal| {
            let t = Teleporter::default();
            let (w, d) = match here.front.along_z() {
                true => (t.w, t.d),
                false => (t.d, t.w),
            };
            // Far enough in front not to touch it.
            let to = Vec3::new(there.x, there.y, there.z) + toward(there.front) * 1.5;
            let (fx, fz) = there.front.vector();
            Piece::Teleporter(Teleporter {
                name: format!("{name}_{end}"),
                x: here.x,
                y: here.y,
                z: here.z,
                w,
                d,
                to_x: to.x,
                to_y: to.y,
                to_z: to.z,
                facing: fx.atan2(-fz).to_degrees().rem_euclid(360.0),
                ..t
            })
        };
        Ok(tidy(vec![one("a", &a, &b), one("b", &b, &a)]))
    }
}

/// Whole millimetres, so files stay easy to read.
fn tidy(mut pieces: Vec<Piece>) -> Vec<Piece> {
    let r = |v: &mut f32| *v = crate::floor::round(*v);
    for p in &mut pieces {
        match p {
            Piece::Stairs(s) => [&mut s.x, &mut s.z, &mut s.w, &mut s.h, &mut s.d]
                .into_iter()
                .for_each(r),
            Piece::Cut(s) => [&mut s.x, &mut s.y, &mut s.z, &mut s.w, &mut s.h, &mut s.d]
                .into_iter()
                .for_each(r),
            Piece::Block(s) => [&mut s.x, &mut s.y, &mut s.z, &mut s.w, &mut s.h, &mut s.d]
                .into_iter()
                .for_each(r),
            Piece::Lamp(s) => [&mut s.x, &mut s.y, &mut s.z].into_iter().for_each(r),
            Piece::Brush(s) => {
                [&mut s.x, &mut s.y, &mut s.z].into_iter().for_each(r);
                s.points.iter_mut().flatten().for_each(r);
            }
            Piece::Teleporter(s) => [&mut s.to_x, &mut s.to_y, &mut s.to_z, &mut s.facing]
                .into_iter()
                .for_each(r),
            _ => {}
        }
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::check;
    use crate::command::{apply, apply_all, parse};
    use crate::level::{Marker, MarkerType, Preset};

    /// Two storeys, with the start below and the goal above.
    fn two_storeys() -> Level {
        let mut l = Level::new("t", Preset::Fps);
        for (name, y, h) in [("down", 0.0, 3.6), ("up", 4.0, 3.0)] {
            l.pieces.push(Piece::Room(Room {
                name: name.into(),
                y,
                w: 16.0,
                d: 16.0,
                h,
                ceiling: true,
                ..Room::default()
            }));
        }
        for (name, marker, x, y, z) in [
            ("start", MarkerType::Start, -6.0, 0.0, 6.0),
            ("goal", MarkerType::Goal, 6.0, 4.0, 6.0),
        ] {
            l.pieces.push(Piece::Marker(Marker {
                name: name.into(),
                marker,
                x,
                y,
                z,
                ..Marker::default()
            }));
        }
        l
    }

    fn build(l: &mut Level, group: &str) -> Vec<String> {
        let text = format!(r#"{{"op":"build","group":{group}}}"#);
        apply_all(l, &parse(&text).unwrap()).unwrap().created
    }

    #[test]
    fn a_stairway_leads_up_whichever_way_it_climbs() {
        for up in ["north", "south", "east", "west"] {
            let mut l = two_storeys();
            assert!(check(&l).errors() > 0, "no way up yet");
            let made = build(
                &mut l,
                &format!(r#"{{"kind":"stairway","name":"st","to_y":4,"up":"{up}"}}"#),
            );
            let names = [
                "st",
                "st_hole",
                "st_rail_right",
                "st_rail_left",
                "st_rail_back",
            ];
            assert_eq!(made, names);
            let r = check(&l);
            assert!(r.route.is_some(), "{up}: {:?}", r.problems);
            assert_eq!(r.errors() + r.warnings(), 0, "{up}: {:?}", r.problems);
        }
    }

    #[test]
    fn a_railing_follows_its_points_and_may_climb() {
        let mut l = Level::new("t", Preset::Fps);
        let made = build(
            &mut l,
            r#"{"kind":"railing","name":"r","points":[[0,0,0],[4,0,0],[4,2,5]]}"#,
        );
        assert_eq!(made, ["r_1", "r_2"]);
        assert!(matches!(l.get("r_1"), Some(Piece::Block(b)) if b.w == 4.1 && b.d == 0.1));
        assert!(matches!(l.get("r_2"), Some(Piece::Brush(_))));
        let bars = build(
            &mut l,
            r#"{"kind":"railing","points":[[0,0,9],[2,0,9]],"bars":0.5,"h":2}"#,
        );
        assert_eq!(bars.len(), 6, "five bars and the top: {bars:?}");
    }

    #[test]
    fn a_torch_hangs_on_the_inside_of_its_wall() {
        let mut l = two_storeys();
        build(
            &mut l,
            r#"{"kind":"torch","room":"up","side":"east","offset":2}"#,
        );
        let Some(Piece::Lamp(lamp)) = l.get("torch_1_light") else {
            panic!("no lamp")
        };
        assert!(lamp.x < 7.8 && lamp.x > 7.0 && lamp.y > 6.0, "{lamp:?}");
        assert_eq!(lamp.z, 2.0);
        let nowhere = parse(r#"{"op":"build","group":{"kind":"torch","room":"no"}}"#).unwrap();
        assert!(apply(&mut l, &nowhere[0]).is_err());
    }

    #[test]
    fn portals_lead_to_the_front_of_each_other() {
        let mut l = two_storeys();
        build(
            &mut l,
            r#"{"kind":"portals","name":"p","a":{"x":0,"z":-7,"front":"south"},"b":{"x":7,"y":4,"z":0,"front":"west"}}"#,
        );
        let Some(Piece::Teleporter(a)) = l.get("p_a") else {
            panic!("no teleporter")
        };
        assert_eq!([a.to_x, a.to_y, a.to_z, a.facing], [5.5, 4.0, 0.0, 270.0]);
        let r = check(&l);
        assert_eq!(r.errors() + r.warnings(), 0, "{:?}", r.problems);
    }

    #[test]
    fn groups_without_a_name_do_not_share_one() {
        let mut l = two_storeys();
        let torch = r#"{"kind":"torch","room":"up"}"#;
        assert_eq!(build(&mut l, torch), ["torch_1", "torch_1_light"]);
        assert_eq!(build(&mut l, torch), ["torch_2", "torch_2_light"]);
    }

    #[test]
    fn a_room_beside_another_shares_its_wall_and_has_a_door() {
        let mut l = Level::new("t", crate::level::Preset::Fps);
        let all = r#"[{"op":"add","piece":{"kind":"room","name":"hall","x":3,"y":4,"w":10,"d":8,"h":3,"ceiling":true}},
            {"op":"build","group":{"kind":"adjoin","name":"vault","room":"hall","side":"east","w":6,"d":4,"offset":3}},
            {"op":"add","in":"vault","piece":{"kind":"marker","marker":"goal","name":"goal","x":1}},
            {"op":"add","in":"hall","piece":{"kind":"marker","marker":"start","name":"start","x":-3}}]"#;
        apply_all(&mut l, &parse(all).unwrap()).unwrap();
        let v = l.room("vault").unwrap();
        assert_eq!((v.x, v.y, v.z, v.h, v.ceiling), (11.0, 4.0, 3.0, 3.0, true));
        let goal = l.markers().find(|m| m.name == "goal").unwrap();
        assert_eq!((goal.x, goal.y, goal.z), (12.0, 4.0, 3.0));
        let r = check(&l);
        assert_eq!(r.errors(), 0, "{:?}", r.problems);
        assert!(r.route.is_some());
        let again = r#"{"op":"build","group":{"kind":"adjoin","name":"b","room":"hall","side":"east","w":6,"d":4}}"#;
        let err = apply_all(&mut l, &parse(again).unwrap()).unwrap_err();
        assert!(format!("{err:#}").contains("into vault"), "{err:#}");
        let far = r#"{"op":"build","group":{"kind":"adjoin","name":"b","room":"hall","side":"north","w":4,"d":4,"offset":7}}"#;
        let err = apply_all(&mut l, &parse(far).unwrap()).unwrap_err();
        assert!(format!("{err:#}").contains("smaller offset"), "{err:#}");
    }

    #[test]
    fn portals_stand_in_the_rooms_they_name() {
        let mut l = Level::new("t", crate::level::Preset::Fps);
        let all = r#"[{"op":"add","piece":{"kind":"room","name":"a"}},
            {"op":"add","piece":{"kind":"room","name":"b","x":30,"y":5}},
            {"op":"build","group":{"kind":"portals","name":"p","a":{"room":"a"},"b":{"room":"b","x":2}}}]"#;
        apply_all(&mut l, &parse(all).unwrap()).unwrap();
        let at = |n: &str| l.pieces[l.find(n).unwrap()].position().unwrap();
        assert_eq!((at("p_a"), at("p_b")), ([0.0, 0.0, 0.0], [32.0, 5.0, 0.0]));
    }
}

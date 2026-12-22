//! The level: player sizes, the grid, and the list of pieces. This is what a
//! `.blockout.json` file holds. Every piece is a few numbers (where, how big,
//! what for); [`crate::geom::build`] turns them into shapes.
//!
//! Axes: Y is up, metres. Seen from above, north is -Z, south +Z, east +X,
//! west -X. Pieces are placed by the centre of their footprint (`x`, `z`) and
//! the height of their bottom (`y`). Everything is axis-aligned.

use std::collections::HashSet;

use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::floor::{Floor, LEAST_APART};

/// The value of [`Level::format`] this version writes and reads.
pub const FORMAT: &str = "blockout/1";

/// A whole level, as saved in a `.blockout.json` file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Level {
    /// Always `blockout/1` for this version.
    pub format: String,
    /// A title for the level.
    pub name: String,
    /// The player's sizes and movement. The checks and play mode use them.
    pub player: Player,
    /// The snapping step in metres.
    pub grid: f32,
    /// The storeys, by name and height. Empty means they follow from the
    /// heights of the rooms. A piece is on the highest floor not above it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub floors: Vec<Floor>,
    /// Every piece of the level. Names are unique.
    pub pieces: Vec<Piece>,
}

impl Default for Level {
    fn default() -> Self {
        Self {
            format: FORMAT.into(),
            name: String::new(),
            player: Player::default(),
            grid: 0.25,
            floors: Vec::new(),
            pieces: Vec::new(),
        }
    }
}

/// The player's sizes and movement, in metres, seconds and degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Player {
    /// Standing height.
    pub height: f32,
    /// Half the player's width.
    pub radius: f32,
    /// Height of the eyes above the feet (first-person camera).
    pub eye: f32,
    /// Walking speed, metres per second.
    pub walk: f32,
    /// Running speed, metres per second.
    pub run: f32,
    /// How high a jump lifts the feet.
    pub jump: f32,
    /// The tallest step the player walks up without jumping.
    pub step: f32,
    /// The steepest slope the player walks up, in degrees.
    pub slope: f32,
    /// Gravity, metres per second squared. Games use more than the real 9.8.
    pub gravity: f32,
}

impl Default for Player {
    fn default() -> Self {
        Self::preset(Preset::Fps)
    }
}

/// Starting sizes for a kind of game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    /// First-person shooter.
    Fps,
    /// Third-person action.
    ThirdPerson,
    /// Platformer: higher, longer jumps.
    Platformer,
}

impl Preset {
    pub const ALL: [Preset; 3] = [Preset::Fps, Preset::ThirdPerson, Preset::Platformer];

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "fps" => Some(Self::Fps),
            "third_person" | "third-person" | "tps" => Some(Self::ThirdPerson),
            "platformer" => Some(Self::Platformer),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Fps => "First person",
            Self::ThirdPerson => "Third person",
            Self::Platformer => "Platformer",
        }
    }
}

impl Player {
    pub fn preset(preset: Preset) -> Self {
        match preset {
            Preset::Fps => Self {
                height: 1.8,
                radius: 0.35,
                eye: 1.65,
                walk: 4.5,
                run: 7.0,
                jump: 1.25,
                step: 0.45,
                slope: 45.0,
                gravity: 20.0,
            },
            Preset::ThirdPerson => Self {
                height: 1.8,
                radius: 0.4,
                eye: 1.65,
                walk: 4.0,
                run: 6.5,
                jump: 1.0,
                step: 0.45,
                slope: 45.0,
                gravity: 20.0,
            },
            Preset::Platformer => Self {
                height: 1.6,
                radius: 0.35,
                eye: 1.45,
                walk: 6.0,
                run: 9.0,
                jump: 2.5,
                step: 0.45,
                slope: 50.0,
                gravity: 25.0,
            },
        }
    }

    /// Upward speed at the start of a jump that reaches [`Player::jump`].
    pub fn jump_speed(&self) -> f32 {
        (2.0 * self.gravity * self.jump).sqrt()
    }

    /// How far a running jump carries the player, landing `dy` metres above
    /// the take-off (negative: below). `None` when `dy` is out of reach.
    pub fn jump_reach(&self, dy: f32) -> Option<f32> {
        let v = self.jump_speed();
        let g = self.gravity;
        let disc = v * v - 2.0 * g * dy;
        if disc < 0.0 {
            return None;
        }
        let t = (v + disc.sqrt()) / g;
        Some(self.run * t)
    }

    /// The widest gap a running jump clears between floors at one height.
    pub fn jump_distance(&self) -> f32 {
        self.jump_reach(0.0).unwrap_or(0.0)
    }
}

/// A compass direction, seen from above: north is -Z, east is +X.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Dir {
    North,
    South,
    East,
    West,
}

impl Dir {
    pub const ALL: [Dir; 4] = [Dir::North, Dir::South, Dir::East, Dir::West];

    /// The unit step on the ground plane, as (x, z).
    pub fn vector(self) -> (f32, f32) {
        match self {
            Dir::North => (0.0, -1.0),
            Dir::South => (0.0, 1.0),
            Dir::East => (1.0, 0.0),
            Dir::West => (-1.0, 0.0),
        }
    }

    /// True for north and south: the direction runs along Z.
    pub fn along_z(self) -> bool {
        matches!(self, Dir::North | Dir::South)
    }

    pub fn name(self) -> &'static str {
        match self {
            Dir::North => "north",
            Dir::South => "south",
            Dir::East => "east",
            Dir::West => "west",
        }
    }

    pub fn turn_right(self) -> Dir {
        match self {
            Dir::North => Dir::East,
            Dir::East => Dir::South,
            Dir::South => Dir::West,
            Dir::West => Dir::North,
        }
    }
}

/// What a shape is for. It sets the colour, and how play and the checks
/// treat it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Something solid with no special meaning.
    Solid,
    /// A surface to walk on.
    Floor,
    /// A wall.
    Wall,
    /// Cover to hide behind.
    Cover,
    /// Something to climb or mantle onto.
    Climb,
    /// Hurts or kills the player: not a place to stand.
    Danger,
    /// An invisible wall: blocks the player, drawn see-through.
    Blocker,
    /// Decoration: drawn, but the player walks through it.
    Deco,
}

impl Role {
    pub const ALL: [Role; 8] = [
        Role::Solid,
        Role::Floor,
        Role::Wall,
        Role::Cover,
        Role::Climb,
        Role::Danger,
        Role::Blocker,
        Role::Deco,
    ];

    /// The colour shapes of this role are drawn in, as sRGB.
    pub fn color(self) -> [f32; 3] {
        match self {
            Role::Solid => [0.62, 0.62, 0.65],
            Role::Floor => [0.80, 0.79, 0.75],
            Role::Wall => [0.56, 0.60, 0.66],
            Role::Cover => [0.92, 0.63, 0.27],
            Role::Climb => [0.38, 0.72, 0.42],
            Role::Danger => [0.88, 0.28, 0.24],
            Role::Blocker => [0.64, 0.45, 0.88],
            Role::Deco => [0.62, 0.74, 0.86],
        }
    }

    /// The player collides with it.
    pub fn collides(self) -> bool {
        self != Role::Deco
    }

    /// The player may stand on its top. Not on walls: their tops are too
    /// thin and rarely meant to be walked on (use `solid` for that).
    pub fn standable(self) -> bool {
        !matches!(self, Role::Wall | Role::Danger | Role::Blocker | Role::Deco)
    }

    pub fn name(self) -> &'static str {
        match self {
            Role::Solid => "solid",
            Role::Floor => "floor",
            Role::Wall => "wall",
            Role::Cover => "cover",
            Role::Climb => "climb",
            Role::Danger => "danger",
            Role::Blocker => "blocker",
            Role::Deco => "deco",
        }
    }
}

/// One piece of the level. `kind` says which.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Piece {
    Room(Room),
    Block(Block),
    Ramp(Ramp),
    Stairs(Stairs),
    Pillar(Pillar),
    Opening(Opening),
    Cut(Cut),
    Marker(Marker),
    Note(Note),
}

/// A rectangular room: a floor, four walls around its edge (centred on the
/// edge line) and, if asked, a ceiling. Rooms that touch share one wall.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Room {
    pub name: String,
    /// Centre of the floor, east-west.
    pub x: f32,
    /// Height of the floor's top.
    pub y: f32,
    /// Centre of the floor, north-south.
    pub z: f32,
    /// Size east-west, wall centre to wall centre.
    pub w: f32,
    /// Size north-south, wall centre to wall centre.
    pub d: f32,
    /// Wall height above the floor.
    pub h: f32,
    /// Wall thickness.
    pub wall: f32,
    /// Build the four walls. Off for an open platform or yard.
    pub walls: bool,
    /// Build the floor.
    pub floor: bool,
    /// Build a ceiling on top of the walls.
    pub ceiling: bool,
}

impl Default for Room {
    fn default() -> Self {
        Self {
            name: String::new(),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 8.0,
            d: 8.0,
            h: 3.5,
            wall: 0.25,
            walls: true,
            floor: true,
            ceiling: false,
        }
    }
}

/// A box.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Block {
    pub name: String,
    pub x: f32,
    /// Height of the bottom.
    pub y: f32,
    pub z: f32,
    /// Size east-west.
    pub w: f32,
    /// Height.
    pub h: f32,
    /// Size north-south.
    pub d: f32,
    pub role: Role,
}

impl Default for Block {
    fn default() -> Self {
        Self {
            name: String::new(),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
            h: 1.0,
            d: 1.0,
            role: Role::Solid,
        }
    }
}

/// A sloped block, rising from `y` at one end to `y + h` at the end it
/// faces (`up`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Ramp {
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
    pub h: f32,
    pub d: f32,
    /// The direction it rises toward.
    pub up: Dir,
    pub role: Role,
}

impl Default for Ramp {
    fn default() -> Self {
        Self {
            name: String::new(),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 2.0,
            h: 1.0,
            d: 4.0,
            up: Dir::North,
            role: Role::Floor,
        }
    }
}

/// A flight of stairs, climbing from `y` to `y + h` toward `up`. Solid
/// underneath.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Stairs {
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
    pub h: f32,
    pub d: f32,
    /// The direction it climbs toward.
    pub up: Dir,
    /// Number of steps; 0 works it out (steps of at most 0.2 m).
    pub steps: u32,
    pub role: Role,
}

impl Default for Stairs {
    fn default() -> Self {
        Self {
            name: String::new(),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 2.0,
            h: 3.0,
            d: 5.0,
            up: Dir::North,
            steps: 0,
            role: Role::Floor,
        }
    }
}

impl Stairs {
    /// The number of steps drawn.
    pub fn step_count(&self) -> u32 {
        if self.steps > 0 {
            self.steps
        } else {
            ((self.h / 0.2).ceil() as u32).max(1)
        }
    }
}

/// An upright cylinder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Pillar {
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub radius: f32,
    pub h: f32,
    pub role: Role,
}

impl Default for Pillar {
    fn default() -> Self {
        Self {
            name: String::new(),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            radius: 0.5,
            h: 3.0,
            role: Role::Solid,
        }
    }
}

/// A door or window in one wall of a room. It also cuts the wall of a room
/// that shares that wall.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Opening {
    pub name: String,
    /// The room whose wall it is in.
    pub room: String,
    /// Which wall of the room.
    pub side: Dir,
    /// Centre of the opening from the middle of the wall, toward east (north
    /// and south walls) or south (east and west walls).
    pub offset: f32,
    pub width: f32,
    pub height: f32,
    /// Height of the bottom above the room's floor: 0 for a door, more for a
    /// window.
    pub sill: f32,
}

impl Default for Opening {
    fn default() -> Self {
        Self {
            name: String::new(),
            room: String::new(),
            side: Dir::North,
            offset: 0.0,
            width: 1.5,
            height: 2.5,
            sill: 0.0,
        }
    }
}

/// A box-shaped hole cut out of rooms' floors, walls and ceilings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Cut {
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
    pub h: f32,
    pub d: f32,
}

impl Default for Cut {
    fn default() -> Self {
        Self {
            name: String::new(),
            x: 0.0,
            y: -1.0,
            z: 0.0,
            w: 2.0,
            h: 2.0,
            d: 2.0,
        }
    }
}

/// What a marker stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MarkerType {
    /// Where the player starts. One per level.
    Start,
    /// Where the level ends.
    Goal,
    Checkpoint,
    /// Where an enemy stands.
    Enemy,
    Pickup,
    /// A camera spot, for review images.
    Camera,
}

impl MarkerType {
    pub const ALL: [MarkerType; 6] = [
        MarkerType::Start,
        MarkerType::Goal,
        MarkerType::Checkpoint,
        MarkerType::Enemy,
        MarkerType::Pickup,
        MarkerType::Camera,
    ];

    pub fn color(self) -> [f32; 3] {
        match self {
            MarkerType::Start => [0.20, 0.80, 0.35],
            MarkerType::Goal => [0.98, 0.80, 0.15],
            MarkerType::Checkpoint => [0.20, 0.75, 0.90],
            MarkerType::Enemy => [0.90, 0.20, 0.25],
            MarkerType::Pickup => [0.95, 0.55, 0.95],
            MarkerType::Camera => [0.95, 0.95, 0.95],
        }
    }

    /// The player must be able to reach it.
    pub fn must_reach(self) -> bool {
        matches!(
            self,
            MarkerType::Goal | MarkerType::Checkpoint | MarkerType::Pickup
        )
    }

    pub fn name(self) -> &'static str {
        match self {
            MarkerType::Start => "start",
            MarkerType::Goal => "goal",
            MarkerType::Checkpoint => "checkpoint",
            MarkerType::Enemy => "enemy",
            MarkerType::Pickup => "pickup",
            MarkerType::Camera => "camera",
        }
    }
}

/// A point of interest: player start, goal, enemy spot and so on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Marker {
    pub name: String,
    pub marker: MarkerType,
    pub x: f32,
    /// Height of the feet (or of a camera's lens).
    pub y: f32,
    pub z: f32,
    /// Which way it faces, degrees clockwise from north.
    pub facing: f32,
    /// Camera markers: degrees up (positive) or down (negative).
    pub pitch: f32,
}

impl Default for Marker {
    fn default() -> Self {
        Self {
            name: String::new(),
            marker: MarkerType::Start,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            facing: 0.0,
            pitch: 0.0,
        }
    }
}

/// A review comment pinned to a place in the level.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Note {
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub text: String,
    pub author: String,
}

impl Piece {
    pub fn name(&self) -> &str {
        match self {
            Piece::Room(p) => &p.name,
            Piece::Block(p) => &p.name,
            Piece::Ramp(p) => &p.name,
            Piece::Stairs(p) => &p.name,
            Piece::Pillar(p) => &p.name,
            Piece::Opening(p) => &p.name,
            Piece::Cut(p) => &p.name,
            Piece::Marker(p) => &p.name,
            Piece::Note(p) => &p.name,
        }
    }

    pub fn name_mut(&mut self) -> &mut String {
        match self {
            Piece::Room(p) => &mut p.name,
            Piece::Block(p) => &mut p.name,
            Piece::Ramp(p) => &mut p.name,
            Piece::Stairs(p) => &mut p.name,
            Piece::Pillar(p) => &mut p.name,
            Piece::Opening(p) => &mut p.name,
            Piece::Cut(p) => &mut p.name,
            Piece::Marker(p) => &mut p.name,
            Piece::Note(p) => &mut p.name,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Piece::Room(_) => "room",
            Piece::Block(_) => "block",
            Piece::Ramp(_) => "ramp",
            Piece::Stairs(_) => "stairs",
            Piece::Pillar(_) => "pillar",
            Piece::Opening(_) => "opening",
            Piece::Cut(_) => "cut",
            Piece::Marker(m) => m.marker.name(),
            Piece::Note(_) => "note",
        }
    }

    /// The piece's position (centre of the footprint, bottom), if it has one
    /// of its own. Openings sit on their room's wall.
    pub fn position(&self) -> Option<[f32; 3]> {
        match self {
            Piece::Room(p) => Some([p.x, p.y, p.z]),
            Piece::Block(p) => Some([p.x, p.y, p.z]),
            Piece::Ramp(p) => Some([p.x, p.y, p.z]),
            Piece::Stairs(p) => Some([p.x, p.y, p.z]),
            Piece::Pillar(p) => Some([p.x, p.y, p.z]),
            Piece::Cut(p) => Some([p.x, p.y, p.z]),
            Piece::Marker(p) => Some([p.x, p.y, p.z]),
            Piece::Note(p) => Some([p.x, p.y, p.z]),
            Piece::Opening(_) => None,
        }
    }

    /// Moves the piece by `by`. An opening slides along its wall by the part
    /// of `by` that runs along it.
    pub fn translate(&mut self, by: [f32; 3]) {
        let [dx, dy, dz] = by;
        macro_rules! shift {
            ($p:expr) => {{
                $p.x += dx;
                $p.y += dy;
                $p.z += dz;
            }};
        }
        match self {
            Piece::Room(p) => shift!(p),
            Piece::Block(p) => shift!(p),
            Piece::Ramp(p) => shift!(p),
            Piece::Stairs(p) => shift!(p),
            Piece::Pillar(p) => shift!(p),
            Piece::Cut(p) => shift!(p),
            Piece::Marker(p) => shift!(p),
            Piece::Note(p) => shift!(p),
            Piece::Opening(o) => {
                o.offset += if o.side.along_z() { dx } else { dz };
                o.sill = (o.sill + dy).max(0.0);
            }
        }
    }

    /// Rounds the height to whole millimetres, after sums that leave it a
    /// hair off.
    pub(crate) fn round_height(&mut self) {
        let y = match self {
            Piece::Room(p) => &mut p.y,
            Piece::Block(p) => &mut p.y,
            Piece::Ramp(p) => &mut p.y,
            Piece::Stairs(p) => &mut p.y,
            Piece::Pillar(p) => &mut p.y,
            Piece::Cut(p) => &mut p.y,
            Piece::Marker(p) => &mut p.y,
            Piece::Note(p) => &mut p.y,
            Piece::Opening(_) => return,
        };
        *y = crate::floor::round(*y);
    }

    /// The default role of shapes made from this piece.
    pub fn role(&self) -> Option<Role> {
        match self {
            Piece::Block(p) => Some(p.role),
            Piece::Ramp(p) => Some(p.role),
            Piece::Stairs(p) => Some(p.role),
            Piece::Pillar(p) => Some(p.role),
            _ => None,
        }
    }
}

impl Level {
    pub fn new(name: &str, preset: Preset) -> Self {
        Self {
            name: name.into(),
            player: Player::preset(preset),
            ..Self::default()
        }
    }

    /// Reads a level from JSON text.
    pub fn from_json(text: &str) -> Result<Self> {
        let mut level: Level = serde_json::from_str(text)?;
        if level.format != FORMAT {
            bail!(
                "this file is in format {:?}; this version reads {FORMAT:?}",
                level.format
            );
        }
        level.fill_names();
        level.validate()?;
        Ok(level)
    }

    /// Reads a level file.
    pub fn load(path: &std::path::Path) -> Result<Self> {
        use anyhow::Context as _;
        let text = std::fs::read_to_string(path).with_context(|| format!("{}", path.display()))?;
        Self::from_json(&text).with_context(|| format!("{}", path.display()))
    }

    /// Writes the level through a temporary file and a rename, so a crash
    /// never leaves half a file.
    pub fn save(&self, path: &std::path::Path) -> Result<()> {
        use anyhow::Context as _;
        if let Some(dir) = path.parent()
            && !dir.as_os_str().is_empty()
        {
            std::fs::create_dir_all(dir).with_context(|| format!("{}", dir.display()))?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, self.to_json()).with_context(|| format!("{}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("{}", path.display()))
    }

    /// The level as JSON: one piece per line, so a change to a piece shows
    /// as a one-line difference in git.
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\n");
        out += &format!("  \"format\": {},\n", json(&self.format));
        out += &format!("  \"name\": {},\n", json(&self.name));
        out += &format!("  \"player\": {},\n", json(&self.player));
        out += &format!("  \"grid\": {},\n", json(&self.grid));
        if !self.floors.is_empty() {
            let floors: Vec<String> = self.floors.iter().map(json).collect();
            out += &format!("  \"floors\": [\n    {}\n  ],\n", floors.join(",\n    "));
        }
        out += "  \"pieces\": [";
        for (i, piece) in self.pieces.iter().enumerate() {
            out += if i == 0 { "\n    " } else { ",\n    " };
            out += &json(piece);
        }
        out += if self.pieces.is_empty() {
            "]\n"
        } else {
            "\n  ]\n"
        };
        out += "}\n";
        out
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        self.pieces.iter().position(|p| p.name() == name)
    }

    pub fn get(&self, name: &str) -> Option<&Piece> {
        self.pieces.iter().find(|p| p.name() == name)
    }

    pub fn room(&self, name: &str) -> Option<&Room> {
        self.pieces.iter().find_map(|p| match p {
            Piece::Room(r) if r.name == name => Some(r),
            _ => None,
        })
    }

    pub fn markers(&self) -> impl Iterator<Item = &Marker> {
        self.pieces.iter().filter_map(|p| match p {
            Piece::Marker(m) => Some(m),
            _ => None,
        })
    }

    pub fn start(&self) -> Option<&Marker> {
        self.markers().find(|m| m.marker == MarkerType::Start)
    }

    /// A name no piece has yet: `base`, else `base_2`, `base_3`...
    pub fn unique_name(&self, base: &str) -> String {
        let base = if base.is_empty() { "piece" } else { base };
        let taken: HashSet<&str> = self.pieces.iter().map(|p| p.name()).collect();
        if !taken.contains(base) {
            return base.to_string();
        }
        // "room_3" counts on from 3 rather than making "room_3_2".
        let (stem, from) = match base.rsplit_once('_') {
            Some((stem, n)) if !stem.is_empty() && n.parse::<u32>().is_ok() => {
                (stem, n.parse::<u32>().unwrap() + 1)
            }
            _ => (base, 2),
        };
        (from..)
            .map(|n| format!("{stem}_{n}"))
            .find(|n| !taken.contains(n.as_str()))
            .unwrap()
    }

    /// Gives every unnamed piece a name from its kind (`room_2`, `block_5`).
    pub fn fill_names(&mut self) {
        for i in 0..self.pieces.len() {
            if self.pieces[i].name().is_empty() {
                let mut base = self.pieces[i].kind().to_string();
                if let Piece::Opening(o) = &self.pieces[i] {
                    base = format!("{}_{}_door", o.room, o.side.name());
                }
                let name = self.unique_name(&format!("{base}_1"));
                *self.pieces[i].name_mut() = name;
            }
        }
    }

    /// Checks what would make the level impossible to build: duplicate
    /// names, sizes that are not positive. (Design problems are found by
    /// [`crate::check`] instead.)
    pub fn validate(&self) -> Result<()> {
        let mut seen = HashSet::new();
        for p in &self.pieces {
            if p.name().is_empty() {
                bail!("a {} has no name", p.kind());
            }
            if !seen.insert(p.name()) {
                bail!("two pieces are named {:?}", p.name());
            }
            let sizes: Vec<(&str, f32)> = match p {
                Piece::Room(r) => vec![("w", r.w), ("d", r.d), ("h", r.h), ("wall", r.wall)],
                Piece::Block(b) => vec![("w", b.w), ("h", b.h), ("d", b.d)],
                Piece::Ramp(b) => vec![("w", b.w), ("h", b.h), ("d", b.d)],
                Piece::Stairs(b) => vec![("w", b.w), ("h", b.h), ("d", b.d)],
                Piece::Pillar(b) => vec![("radius", b.radius), ("h", b.h)],
                Piece::Cut(b) => vec![("w", b.w), ("h", b.h), ("d", b.d)],
                Piece::Opening(o) => vec![("width", o.width), ("height", o.height)],
                _ => vec![],
            };
            for (field, v) in sizes {
                if !(v > 0.0 && v.is_finite()) {
                    bail!("{}: {field} must be more than 0 (it is {v})", p.name());
                }
            }
        }
        for (i, f) in self.floors.iter().enumerate() {
            if f.name.is_empty() {
                bail!("a floor has no name");
            }
            if !f.y.is_finite() {
                bail!("floor {}: y must be a height in metres", f.name);
            }
            for g in &self.floors[..i] {
                if f.name == g.name {
                    bail!("two floors are named {:?}", f.name);
                }
                if (f.y - g.y).abs() < LEAST_APART {
                    bail!(
                        "floors {} ({} m) and {} ({} m) must be at least {LEAST_APART} m apart",
                        g.name,
                        g.y,
                        f.name,
                        f.y
                    );
                }
            }
        }
        if self.grid.is_nan() || self.grid <= 0.0 {
            bail!("grid must be more than 0");
        }
        Ok(())
    }
}

fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("level values serialize")
}

/// Rounds `v` to the nearest multiple of `step`.
pub fn snap(v: f32, step: f32) -> f32 {
    if step <= 0.0 {
        return v;
    }
    let s = (v / step).round() * step;
    // Keep -0.0 out of files.
    if s == 0.0 { 0.0 } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Level {
        let mut level = Level::new("Test", Preset::Fps);
        level.pieces.push(Piece::Room(Room {
            name: "hall".into(),
            ..Room::default()
        }));
        level.pieces.push(Piece::Block(Block {
            name: "crate".into(),
            role: Role::Cover,
            ..Block::default()
        }));
        level.pieces.push(Piece::Marker(Marker {
            name: "start".into(),
            ..Marker::default()
        }));
        level
    }

    #[test]
    fn a_level_saves_and_loads_back_the_same() {
        let level = sample();
        let text = level.to_json();
        assert_eq!(Level::from_json(&text).unwrap(), level);
    }

    #[test]
    fn each_piece_is_on_its_own_line() {
        let text = sample().to_json();
        assert!(
            text.lines()
                .any(|l| l.trim_start().starts_with("{\"kind\":\"room\""))
        );
        assert!(
            text.lines()
                .any(|l| l.trim_start().starts_with("{\"kind\":\"block\""))
        );
    }

    #[test]
    fn missing_fields_take_their_defaults() {
        let text = r#"{"format":"blockout/1","pieces":[{"kind":"room","name":"a","w":4}]}"#;
        let level = Level::from_json(text).unwrap();
        let Piece::Room(r) = &level.pieces[0] else {
            panic!()
        };
        assert_eq!(r.w, 4.0);
        assert_eq!(r.d, Room::default().d);
    }

    #[test]
    fn a_misspelt_field_is_an_error() {
        let text = r#"{"format":"blockout/1","pieces":[{"kind":"room","name":"a","width":4}]}"#;
        assert!(Level::from_json(text).is_err());
    }

    #[test]
    fn unnamed_pieces_get_names_from_their_kind() {
        let text = r#"{"format":"blockout/1","pieces":[{"kind":"block"},{"kind":"block"}]}"#;
        let level = Level::from_json(text).unwrap();
        assert_eq!(level.pieces[0].name(), "block_1");
        assert_eq!(level.pieces[1].name(), "block_2");
    }

    #[test]
    fn two_pieces_with_one_name_are_refused() {
        let text = r#"{"format":"blockout/1","pieces":[{"kind":"block","name":"a"},{"kind":"room","name":"a"}]}"#;
        assert!(Level::from_json(text).is_err());
    }

    #[test]
    fn a_running_jump_clears_about_five_metres_with_the_fps_preset() {
        let p = Player::preset(Preset::Fps);
        let d = p.jump_distance();
        assert!((4.5..5.5).contains(&d), "{d}");
        // Jumping up to the full jump height lands at the apex.
        assert!(p.jump_reach(p.jump).is_some());
        assert!(p.jump_reach(p.jump + 0.1).is_none());
    }

    #[test]
    fn snapping_rounds_to_the_grid() {
        assert_eq!(snap(1.13, 0.25), 1.25);
        assert_eq!(snap(-0.1, 0.25), 0.0);
        assert!(snap(-0.1, 0.25).is_sign_positive());
    }
}

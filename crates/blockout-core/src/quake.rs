//! Levels of Quake III Arena, turned into Blockout levels.
//!
//! Such a level is made of brushes (solids without dents, given by the
//! planes around them), patches (curved sheets) and entities (places and
//! gadgets: where players appear, items, jump pads, teleporters, lifts).
//! They become our brushes and blocks, curves, markers and gadgets. The
//! pictures on their sides become materials, from the `.pk3` files beside the
//! level. Lights and sounds are left out.
//!
//! It reads the finished level (`.bsp`), the editor's file (`.map`), and
//! `.pk3` files, which are zip files with many levels in them.
//!
//! Quake measures in units, with z up and north along +y. 32 units are one
//! metre here, which makes its player 1.75 m tall.

mod bsp;
mod look;
mod map;
mod zip;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::rc::Rc;

use anyhow::{Context as _, Result, bail};
use glam::{DVec3, Vec3};

use crate::floor::Floor;
use crate::geom::{Aabb, Built, build, piece_bounds, ray_shape};
use crate::hull::Hull;
use crate::level::{
    Block, Brush, Curve, JumpPad, Lamp, Level, Lift, Marker, MarkerType, Piece, Player, Preset,
    Role, Teleporter,
};
use crate::material::{See, Skin};
use look::{Look, Shelf};

/// Quake's units in one metre.
pub const UNITS: f64 = 32.0;

/// What a solid or a sheet is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stuff {
    Is(Role),
    /// Left out: the sky, fog, and helpers for the game's own tools.
    Nothing,
}

/// A plane: the inside is where `normal · p <= dist`.
type Plane = (DVec3, f64);

#[derive(Debug, Clone)]
struct RawBrush {
    planes: Vec<Plane>,
    stuff: Stuff,
    /// How its sides look, as far as the player sees them.
    sides: Vec<RawSide>,
    /// The picture it names, for a brush with no side the player sees.
    named: Option<Rc<str>>,
}

/// The picture on a side of a brush: at a place `p` in the game's units,
/// `u.0 · p + u.1` is how far across it is, and `v` how far down.
#[derive(Debug, Clone)]
struct RawSide {
    /// The game's name for the look.
    shader: Rc<str>,
    normal: DVec3,
    u: Plane,
    v: Plane,
    /// How much of the side is seen, in square units.
    area: f64,
}

#[derive(Debug, Clone)]
struct RawPatch {
    width: usize,
    points: Vec<DVec3>,
    stuff: Stuff,
    /// The look, and where on its picture each point is.
    look: Option<(Rc<str>, Vec<[f64; 2]>)>,
}

/// The shapes of the world or of one gadget.
#[derive(Debug, Clone, Default)]
struct Model {
    brushes: Vec<RawBrush>,
    patches: Vec<RawPatch>,
    /// The box around it, if the file says.
    bounds: Option<(DVec3, DVec3)>,
}

type Fields = HashMap<String, String>;

#[derive(Debug, Clone, Default)]
struct Entity {
    fields: Fields,
    model: Option<usize>,
}

impl Entity {
    fn get(&self, k: &str) -> Option<&str> {
        self.fields.get(k).map(String::as_str)
    }

    fn class(&self) -> &str {
        self.get("classname").unwrap_or("")
    }

    fn number(&self, k: &str) -> Option<f64> {
        self.get(k)?.trim().parse().ok()
    }

    fn flags(&self) -> i64 {
        self.number("spawnflags").unwrap_or(0.0) as i64
    }

    fn origin(&self) -> Option<DVec3> {
        let v: Vec<f64> = self
            .get("origin")?
            .split_whitespace()
            .map(|t| t.parse().ok())
            .collect::<Option<_>>()?;
        let [x, y, z] = v[..] else { return None };
        Some(DVec3::new(x, y, z))
    }

    /// Degrees clockwise from north.
    fn facing(&self) -> f32 {
        let turn = self.number("angle").or_else(|| {
            let angles = self.get("angles")?;
            angles.split_whitespace().nth(1)?.parse().ok()
        });
        ((90.0 - turn.unwrap_or(0.0)).rem_euclid(360.0)) as f32
    }
}

/// A file as read, before it is turned into our pieces.
#[derive(Debug, Clone, Default)]
struct Raw {
    models: Vec<Model>,
    /// The first is the world, with model 0.
    entities: Vec<Entity>,
}

/// A level that was read, and what to know about it.
#[derive(Debug, Clone)]
pub struct Imported {
    pub level: Level,
    /// What was left out or changed, in short sentences.
    pub notes: Vec<String>,
    /// The pictures of its materials, to save beside it.
    pub pictures: BTreeMap<String, Vec<u8>>,
}

fn kind(path: &Path) -> String {
    let e = path.extension().unwrap_or_default();
    e.to_string_lossy().to_ascii_lowercase()
}

/// The path is a file this reads.
pub fn reads(path: &Path) -> bool {
    matches!(kind(path).as_str(), "map" | "bsp" | "pk3")
}

/// The names of the levels in a file.
pub fn levels_in(path: &Path) -> Result<Vec<String>> {
    if kind(path) != "pk3" {
        return Ok(vec![stem(path)]);
    }
    let zip = open_zip(path)?;
    let mut names: Vec<String> = zip.names().filter_map(level_name).collect();
    names.sort();
    names.dedup();
    Ok(names)
}

fn open_zip(path: &Path) -> Result<zip::Zip<std::fs::File>> {
    std::fs::File::open(path)
        .map_err(anyhow::Error::from)
        .and_then(zip::Zip::open)
        .with_context(|| path.display().to_string())
}

fn stem(path: &Path) -> String {
    let s = path.file_stem().unwrap_or_default();
    s.to_string_lossy().to_ascii_lowercase()
}

/// `q3dm1` for `maps/q3dm1.bsp`.
fn level_name(file: &str) -> Option<String> {
    let file = file.to_ascii_lowercase().replace('\\', "/");
    let name = file.strip_prefix("maps/")?.strip_suffix(".bsp")?;
    (!name.contains('/')).then(|| name.to_string())
}

/// Reads a level. A `.pk3` with several needs `name`.
pub fn import(path: &Path, name: Option<&str>) -> Result<Imported> {
    let read = || std::fs::read(path).with_context(|| path.display().to_string());
    match kind(path).as_str() {
        "map" => {
            let bytes = read()?;
            from_map(&String::from_utf8_lossy(&bytes), &stem(path))
        }
        "bsp" => dressed(&read()?, &stem(path), path),
        "pk3" => {
            let names = levels_in(path)?;
            let name = match (name, &names[..]) {
                (Some(n), _) => n.to_ascii_lowercase(),
                (None, [one]) => one.clone(),
                (None, []) => bail!("{} has no levels in it", path.display()),
                (None, _) => bail!(
                    "{} has {} levels: say which. It has {}",
                    path.display(),
                    names.len(),
                    names.join(", ")
                ),
            };
            let mut zip = open_zip(path)?;
            let file = zip
                .names()
                .find(|f| level_name(f).as_ref() == Some(&name))
                .with_context(|| {
                    format!("no level is named {name:?}: it has {}", names.join(", "))
                })?
                .to_string();
            dressed(&zip.read(&file)?, &name, path)
        }
        _ => bail!(
            "{} is not a .map, .bsp or .pk3 file of Quake III Arena",
            path.display()
        ),
    }
    .with_context(|| format!("reading {}", path.display()))
}

/// Reads a finished level, without how its surfaces look.
pub fn from_bsp(bytes: &[u8], name: &str) -> Result<Imported> {
    convert(&bsp::read(bytes)?, name, &Looks::new())
}

/// Reads a finished level, with the looks of its surfaces from the `.pk3`
/// files beside it.
fn dressed(bytes: &[u8], name: &str, path: &Path) -> Result<Imported> {
    let raw = bsp::read(bytes)?;
    let mut shelf = Shelf::near(path);
    let names: BTreeSet<&Rc<str>> = raw
        .models
        .iter()
        .flat_map(|m| {
            let sides = m.brushes.iter().flat_map(|b| &b.sides).map(|s| &s.shader);
            let sheets = m.patches.iter().filter_map(|p| Some(&p.look.as_ref()?.0));
            let named = m.brushes.iter().filter(|b| b.sides.is_empty());
            sides
                .chain(sheets)
                .chain(named.filter_map(|b| b.named.as_ref()))
        })
        .collect();
    let looks = names
        .into_iter()
        .filter_map(|n| Some((n.clone(), shelf.look(n)?)))
        .collect();
    let mut got = convert(&raw, name, &looks)?;
    let used: BTreeSet<&str> = got
        .level
        .materials
        .iter()
        .flat_map(|m| m.images())
        .collect();
    shelf
        .pictures
        .retain(|name, _| used.contains(name.as_str()));
    got.pictures = shelf.pictures;
    Ok(got)
}

/// The looks of a level's surfaces, by the game's names.
type Looks = HashMap<Rc<str>, Look>;

/// Reads the editor's file.
pub fn from_map(text: &str, name: &str) -> Result<Imported> {
    convert(&map::read(text)?, name, &Looks::new())
}

/// From Quake's units and axes to ours.
fn ours(p: DVec3) -> Vec3 {
    let r = |v: f64| ((v / UNITS * 1e4).round() / 1e4) as f32;
    Vec3::new(r(p.x), r(p.z), r(-p.y))
}

fn metres(units: f64) -> f32 {
    ((units / UNITS * 1e4).round() / 1e4) as f32
}

/// The corners where the planes of a brush meet.
fn corners(planes: &[Plane]) -> Vec<DVec3> {
    /// In units: far below what a level can show.
    const NEAR: f64 = 0.05;
    let mut out: Vec<DVec3> = Vec::new();
    for i in 0..planes.len() {
        for j in i + 1..planes.len() {
            let along = planes[i].0.cross(planes[j].0);
            if along.length_squared() < 1e-10 {
                continue;
            }
            for k in j + 1..planes.len() {
                let (a, b, c) = (planes[i], planes[j], planes[k]);
                let det = along.dot(c.0);
                if det.abs() < 1e-6 {
                    continue;
                }
                let p = (b.0.cross(c.0) * a.1 + c.0.cross(a.0) * b.1 + along * c.1) / det;
                if planes.iter().all(|(n, d)| n.dot(p) <= d + NEAR)
                    && !out.iter().any(|q| q.distance_squared(p) < NEAR * NEAR)
                {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// Gives names in the order the pieces come: `solid_1`, `solid_2`.
#[derive(Default)]
struct Names(HashMap<String, u32>);

impl Names {
    fn next(&mut self, base: &str) -> String {
        let n = self.0.entry(base.to_string()).or_default();
        *n += 1;
        format!("{base}_{n}")
    }
}

/// Rounded, for short numbers in the file, and without the -0 of some.
fn short(v: f64, parts: f64) -> f32 {
    ((v * parts).round() / parts + 0.0) as f32
}

/// The looks of a brush's sides, for a piece at `at` made from the brush
/// moved by `by`.
fn skins(brush: &RawBrush, by: DVec3, at: [f32; 3], looks: &Looks) -> Vec<Skin> {
    let mut out = Vec::new();
    let mut most: Vec<(&str, f64)> = Vec::new();
    let [x, y, z] = at.map(f64::from);
    // Our place in the game's units.
    let from = DVec3::new(x, -z, y) * UNITS - by;
    for s in &brush.sides {
        let Some(look) = looks.get(&s.shader) else {
            continue;
        };
        let name = look.material.name.as_str();
        match most.iter_mut().find(|(n, _)| *n == name) {
            Some((_, area)) => *area += s.area,
            None => most.push((name, s.area)),
        }
        let axis = |(along, start): Plane, scale: f64| {
            let g = along * UNITS * scale;
            // Whole pictures make no difference.
            let d = ((along.dot(from) + start) * scale).rem_euclid(1.0);
            Some([g.x, g.z, -g.y, d].map(|v| short(v, 1e5)))
        };
        let n = s.normal;
        out.push(Skin {
            material: name.to_string(),
            to: Some([n.x, n.z, -n.y].map(|v| short(v, 1e4))),
            u: axis(s.u, look.scale[0]),
            v: axis(s.v, look.scale[1]),
        });
    }
    // The sides nobody sees in the game look like most of the others. But a
    // flame is only one side of its brush.
    let bare = brush.stuff == Stuff::Is(Role::Deco)
        || brush.sides.iter().any(|s| {
            let look = looks.get(&s.shader);
            look.is_some_and(|l| l.material.see != See::Solid)
        });
    if let Some((name, _)) = most.iter().max_by(|a, b| a.1.total_cmp(&b.1)) {
        out.push(Skin {
            material: if bare {
                String::new()
            } else {
                name.to_string()
            },
            ..Skin::default()
        });
    }
    if brush.sides.is_empty()
        && brush.stuff == Stuff::Is(Role::Solid)
        && let Some(look) = brush.named.as_ref().and_then(|n| looks.get(n))
        && look.material.see == See::Solid
    {
        out.push(Skin {
            material: look.material.name.clone(),
            ..Skin::default()
        });
    }
    out
}

/// Gives solids without a material that of the piece they touch most. They
/// hold up models and curves, and the game never shows them.
fn borrow(level: &mut Level, looks: &Looks) {
    let shown = |r: Role| r.collides() && !matches!(r, Role::Danger | Role::Blocker);
    let calm: BTreeSet<&str> = looks
        .values()
        .map(|l| &l.material)
        .filter(|m| m.see == See::Solid && m.glow == 0.0)
        .map(|m| m.name.as_str())
        .collect();
    let lenders: Vec<(Aabb, &str)> = level
        .pieces
        .iter()
        .filter(|p| p.role().is_some_and(shown))
        .filter_map(|p| {
            let name = match p {
                Piece::Curve(c) => c.material.as_str(),
                _ => p.skins().last()?.material.as_str(),
            };
            Some((piece_bounds(level, p)?, *calm.get(name)?))
        })
        .collect();
    let borrowed: Vec<(usize, String)> = level
        .pieces
        .iter()
        .enumerate()
        .filter(|(_, p)| matches!(p, Piece::Block(_) | Piece::Brush(_)) && p.skins().is_empty())
        .filter(|(_, p)| p.role().is_some_and(shown))
        .filter_map(|(i, p)| {
            let b = piece_bounds(level, p)?;
            let near = |a: &Aabb| {
                let gap = (a.min - b.max).max(b.min - a.max).max(Vec3::ZERO);
                let reach = Vec3::splat(0.05);
                let touch = Aabb::new(b.min - reach, b.max + reach).intersection(a);
                let shared = if touch.is_empty() {
                    0.0
                } else {
                    touch.volume()
                };
                // The closest, then the one it shares most room with.
                (gap.length() * 20.0).round() * 1e3 - shared
            };
            let best = lenders
                .iter()
                .min_by(|a, b| near(&a.0).total_cmp(&near(&b.0)))?;
            Some((i, best.1.to_string()))
        })
        .collect();
    for (i, material) in borrowed {
        let skin = Skin {
            material,
            ..Skin::default()
        };
        match &mut level.pieces[i] {
            Piece::Block(b) => b.skins.push(skin),
            Piece::Brush(b) => b.skins.push(skin),
            _ => {}
        }
    }
}

/// A brush as one of our pieces: a block when it is a plain box.
fn solid(names: &mut Names, brush: &RawBrush, by: DVec3, looks: &Looks) -> Option<Piece> {
    let Stuff::Is(role) = brush.stuff else {
        return None;
    };
    let points: Vec<Vec3> = corners(&brush.planes)
        .into_iter()
        .map(|p| ours(p + by))
        .collect();
    let hull = Hull::new(&points)?;
    let b = hull.bounds;
    let size = b.size();
    if size.min_element() < 0.005 {
        return None;
    }
    // Wide and low: something to walk on, or a ceiling.
    let role = if role == Role::Solid && size.y <= size.x.min(size.z) * 0.35 {
        Role::Floor
    } else {
        role
    };
    let base = match role {
        Role::Floor => "floor",
        Role::Solid => "solid",
        Role::Blocker => "clip",
        Role::Deco => "deco",
        other => other.name(),
    };
    let name = names.next(base);
    let c = b.center();
    let boxy = hull.faces.len() == 6
        && hull
            .faces
            .iter()
            .all(|f| f.normal.abs().max_element() > 0.999_99);
    let at = [c.x, b.min.y, c.z].map(tidy);
    let skins = skins(brush, by, at, looks);
    if role == Role::Deco && skins.is_empty() {
        return None;
    }
    if boxy {
        return Some(Piece::Block(Block {
            name,
            x: at[0],
            y: at[1],
            z: at[2],
            w: tidy(size.x),
            h: tidy(size.y),
            d: tidy(size.z),
            role,
            skins,
        }));
    }
    if hull.corners.len() > 128 {
        return None;
    }
    Some(Piece::Brush(Brush {
        name,
        x: at[0],
        y: at[1],
        z: at[2],
        points: hull
            .corners
            .iter()
            .map(|p| (*p - Vec3::from(at)).to_array().map(tidy))
            .collect(),
        role,
        skins,
    }))
}

/// To a tenth of a millimetre, for short numbers in the file.
fn tidy(v: f32) -> f32 {
    ((v as f64 * 1e4).round() / 1e4) as f32
}

fn curve(names: &mut Names, patch: &RawPatch, by: DVec3, looks: &Looks) -> Option<Piece> {
    let Stuff::Is(role) = patch.stuff else {
        return None;
    };
    let points: Vec<Vec3> = patch.points.iter().map(|p| ours(*p + by)).collect();
    let b = around(&points)?;
    let at = Vec3::new(b.center().x, b.min.y, b.center().z)
        .to_array()
        .map(tidy);
    let (mut material, mut uv) = (String::new(), Vec::new());
    if let Some((shader, st)) = &patch.look
        && let Some(look) = looks.get(shader)
    {
        material = look.material.name.clone();
        let place = |at: &[f64; 2]| [0, 1].map(|k| short(at[k] * look.scale[k], 1e4));
        uv = st.iter().map(place).collect();
    }
    let c = Curve {
        name: String::new(),
        x: at[0],
        y: at[1],
        z: at[2],
        width: patch.width as u32,
        points: points
            .iter()
            .map(|p| (*p - Vec3::from(at)).to_array().map(tidy))
            .collect(),
        thick: 0.06,
        role,
        material,
        uv,
    };
    if crate::hull::curve_hulls(&c).is_empty() {
        return None;
    }
    let base = if role == Role::Deco {
        "deco_curve"
    } else {
        "curve"
    };
    Some(Piece::Curve(Curve {
        name: names.next(base),
        ..c
    }))
}

fn around(points: &[Vec3]) -> Option<Aabb> {
    Some(Aabb {
        min: points.iter().copied().reduce(Vec3::min)?,
        max: points.iter().copied().reduce(Vec3::max)?,
    })
}

/// The box around a gadget's shapes.
fn model_box(model: &Model, by: DVec3) -> Option<Aabb> {
    if let Some((min, max)) = model.bounds {
        // North is the other way around.
        return Some(Aabb::new(ours(min + by), ours(max + by)));
    }
    let points: Vec<Vec3> = model
        .brushes
        .iter()
        .flat_map(|b| corners(&b.planes))
        .chain(model.patches.iter().flat_map(|p| p.points.iter().copied()))
        .map(|p| ours(p + by))
        .collect();
    around(&points)
}

/// A short name for an item, and how it is in the game.
fn item_name(class: &str) -> Option<&str> {
    Some(match class {
        "item_armor_body" => "red_armor",
        "item_armor_combat" => "yellow_armor",
        "item_armor_shard" => "armor_shard",
        "item_health_small" => "health_5",
        "item_health" => "health_25",
        "item_health_large" => "health_50",
        "item_health_mega" => "mega_health",
        "item_quad" => "quad_damage",
        "item_enviro" => "battle_suit",
        "item_haste" => "haste",
        "item_invis" => "invisibility",
        "item_regen" => "regeneration",
        "item_flight" => "flight",
        "holdable_teleporter" => "personal_teleporter",
        "holdable_medkit" => "medkit",
        "weapon_rocketlauncher" => "rocket_launcher",
        "weapon_grenadelauncher" => "grenade_launcher",
        "weapon_plasmagun" => "plasma_gun",
        "weapon_supershotgun" => "shotgun",
        "team_CTF_redflag" => "red_flag",
        "team_CTF_blueflag" => "blue_flag",
        "team_CTF_neutralflag" => "neutral_flag",
        other => {
            let rest = ["weapon_", "ammo_", "item_", "holdable_"]
                .iter()
                .find_map(|p| other.strip_prefix(p).map(|r| (*p, r)));
            match rest {
                Some(("ammo_", _)) => other,
                Some((_, r)) => r,
                None => return None,
            }
        }
    })
}

fn spawns_player(class: &str) -> bool {
    matches!(class, "info_player_deathmatch" | "info_player_start")
        || (class.starts_with("team_CTF_")
            && (class.ends_with("player") || class.ends_with("spawn")))
}

fn convert(raw: &Raw, name: &str, looks: &Looks) -> Result<Imported> {
    let world = raw.entities.first().context("the file has no world")?;
    let mut names = Names::default();
    let mut left_out: BTreeMap<&str, usize> = BTreeMap::new();
    let mut level = Level::new(name, Preset::Arena);
    if let Some(title) = world.get("message").map(plain).filter(|t| !t.is_empty()) {
        level.name = format!("{name}: {title}");
    }
    if let Some(g) = world.number("gravity").filter(|g| *g > 0.0) {
        level.player.gravity = metres(g);
    }

    let shapes = |names: &mut Names, model: &Model, by: DVec3, level: &mut Level| {
        let solids = model
            .brushes
            .iter()
            .filter_map(|b| solid(names, b, by, looks));
        level.pieces.extend(solids);
        let curves = model
            .patches
            .iter()
            .filter_map(|p| curve(names, p, by, looks));
        level.pieces.extend(curves);
    };
    if let Some(model) = raw.models.first() {
        shapes(&mut names, model, DVec3::ZERO, &mut level);
    }

    let flags = raw
        .entities
        .iter()
        .any(|e| e.class().starts_with("team_CTF_"));
    let named = |target: Option<&str>| -> Option<&Entity> {
        let target = target?;
        raw.entities
            .iter()
            .find(|e| e.get("targetname") == Some(target) && e.origin().is_some())
    };
    // Where players appear and items lie. They go down to the floor once
    // the shapes are built.
    let mut spots: Vec<(Marker, bool)> = Vec::new();
    let mut initial = None;
    for e in &raw.entities[1..] {
        let model = e.model.and_then(|m| raw.models.get(m));
        let by = e.origin().unwrap_or(DVec3::ZERO);
        let bounds = model.and_then(|m| model_box(m, by));
        // Items that are only there with teams.
        if e.get("notfree") == Some("1") && !flags {
            continue;
        }
        match e.class() {
            c if spawns_player(c) => {
                let Some(o) = e.origin() else { continue };
                // The game's player is 24 units above its feet.
                let p = ours(o - DVec3::Z * 24.0);
                let base = match c {
                    c if c.starts_with("team_CTF_red") => "red_spawn",
                    c if c.starts_with("team_CTF_blue") => "blue_spawn",
                    _ => "spawn",
                };
                if e.flags() & 1 != 0 && initial.is_none() {
                    initial = Some(spots.len());
                }
                spots.push((
                    Marker {
                        name: names.next(base),
                        marker: MarkerType::Spawn,
                        x: p.x,
                        y: p.y,
                        z: p.z,
                        facing: e.facing(),
                        ..Marker::default()
                    },
                    true,
                ));
            }
            "trigger_push" => {
                let (Some(b), Some(to)) = (bounds, named(e.get("target"))) else {
                    *left_out.entry("jump pads without a target").or_default() += 1;
                    continue;
                };
                let base = Vec3::new(b.center().x, b.min.y, b.center().z);
                let to = to.origin().unwrap_or_default();
                let top = model.and_then(|m| Some(top_of_throw(m, to - by)? + by));
                let Some(top) = top.map(ours).filter(|t| t.y > base.y) else {
                    *left_out.entry("jump pads that throw down").or_default() += 1;
                    continue;
                };
                let size = b.size();
                level.pieces.push(Piece::JumpPad(JumpPad {
                    name: names.next("jump_pad"),
                    x: tidy(base.x),
                    y: tidy(base.y),
                    z: tidy(base.z),
                    w: tidy(size.x),
                    h: tidy(size.y),
                    d: tidy(size.z),
                    to_x: tidy(top.x),
                    to_y: tidy(top.y),
                    to_z: tidy(top.z),
                }));
            }
            "trigger_teleport" => {
                let (Some(b), Some(exit)) = (bounds, named(e.get("target"))) else {
                    *left_out.entry("teleporters without a target").or_default() += 1;
                    continue;
                };
                let to = ours(exit.origin().unwrap_or_default() - DVec3::Z * 24.0);
                let size = b.size();
                level.pieces.push(Piece::Teleporter(Teleporter {
                    name: names.next("teleporter"),
                    x: tidy(b.center().x),
                    y: tidy(b.min.y),
                    z: tidy(b.center().z),
                    w: tidy(size.x),
                    h: tidy(size.y),
                    d: tidy(size.z),
                    to_x: to.x,
                    to_y: to.y,
                    to_z: to.z,
                    facing: exit.facing(),
                }));
            }
            "trigger_hurt" => {
                if let Some(b) = bounds {
                    let size = b.size();
                    level.pieces.push(Piece::Block(Block {
                        name: names.next("death"),
                        x: tidy(b.center().x),
                        y: tidy(b.min.y),
                        z: tidy(b.center().z),
                        w: tidy(size.x),
                        h: tidy(size.y),
                        d: tidy(size.z),
                        role: Role::Danger,
                        skins: Vec::new(),
                    }));
                }
            }
            c @ ("func_plat" | "func_bobbing" | "func_train") if !shakes(e) => {
                let Some(b) = bounds else { continue };
                let from = Vec3::new(b.center().x, b.min.y, b.center().z);
                let Some((start, end, seconds, wait)) = lift_way(c, e, from, &b, &named) else {
                    *left_out.entry("moving parts without a way").or_default() += 1;
                    continue;
                };
                let size = b.size();
                level.pieces.push(Piece::Lift(Lift {
                    name: names.next("lift"),
                    x: tidy(start.x),
                    y: tidy(start.y),
                    z: tidy(start.z),
                    w: tidy(size.x),
                    h: tidy(size.y),
                    d: tidy(size.z),
                    to_x: tidy(end.x),
                    to_y: tidy(end.y),
                    to_z: tidy(end.z),
                    seconds,
                    wait,
                }));
            }
            // It swings out of the way.
            "func_pendulum" => *left_out.entry("swinging parts").or_default() += 1,
            "func_door" => *left_out.entry("doors (left open)").or_default() += 1,
            c if c.starts_with("func_") => {
                if let Some(m) = model {
                    shapes(&mut names, m, by, &mut level);
                }
                if c == "func_rotating" {
                    *left_out
                        .entry("turning parts (they stand still)")
                        .or_default() += 1;
                }
            }
            "light" => {
                if let Some(mut l) = lamp(e, &named) {
                    l.name = names.next("lamp");
                    level.pieces.push(Piece::Lamp(l));
                }
            }
            "misc_model" | "misc_gamemodel" => {
                *left_out.entry("3D models").or_default() += 1;
            }
            c => {
                let (Some(item), Some(o)) = (item_name(c), e.origin()) else {
                    continue;
                };
                let p = ours(o - DVec3::Z * 15.0);
                spots.push((
                    Marker {
                        name: names.next(item),
                        marker: MarkerType::Pickup,
                        x: p.x,
                        y: p.y,
                        z: p.z,
                        facing: e.facing(),
                        ..Marker::default()
                    },
                    // Some items hang in the air.
                    e.flags() & 1 == 0,
                ));
            }
        }
    }
    if level.pieces.is_empty() {
        bail!("it has no shapes");
    }

    // Down to the floor. The level may say where a game starts; if not, the
    // first place to appear is the start.
    let built = build(&level);
    let player = level.player;
    for piece in &mut level.pieces {
        if let Piece::JumpPad(pad) = piece {
            pad.to_y = tidy(under_ceilings(pad, &built, &player));
        }
    }
    let first = initial.or_else(|| {
        let spawn = |(m, _): &(Marker, bool)| m.marker == MarkerType::Spawn;
        spots.iter().position(spawn)
    });
    let mut heights = Vec::new();
    for (i, (mut m, falls)) in spots.into_iter().enumerate() {
        // The game lets a box fall, which stops at the first thing under any
        // part of it.
        const SIDE: f32 = 15.0 / 32.0 - 0.01;
        let under = [0.0, -SIDE, SIDE]
            .into_iter()
            .flat_map(|dx| [0.0, -SIDE, SIDE].map(|dz| Vec3::new(m.x + dx, m.y + 0.6, m.z + dz)));
        let hit = under
            .flat_map(|from| {
                built
                    .solids
                    .iter()
                    .filter(|s| s.role.collides() && s.role != Role::Blocker)
                    .filter_map(move |s| ray_shape(&s.shape, from, Vec3::NEG_Y))
            })
            // Starting inside something says nothing.
            .filter(|t| *t > 0.0)
            .reduce(f32::min);
        if let Some(t) = hit.filter(|_| falls) {
            m.y = tidy(m.y + 0.6 - t);
        }
        if falls {
            heights.push(m.y);
        }
        if Some(i) == first {
            m.marker = MarkerType::Start;
            m.name = "start".into();
        }
        level.pieces.push(Piece::Marker(m));
    }
    level.floors = floors(heights);
    borrow(&mut level, looks);
    let used: BTreeSet<&str> = level.pieces.iter().flat_map(|p| p.materials()).collect();
    let mut materials: Vec<_> = looks
        .values()
        .map(|l| &l.material)
        .filter(|m| used.contains(m.name.as_str()))
        .cloned()
        .collect();
    materials.sort_by(|a, b| a.name.cmp(&b.name));
    level.materials = materials;
    level.validate()?;

    let mut notes = Vec::new();
    for (what, n) in left_out {
        notes.push(format!("Left out {n} {what}."));
    }
    Ok(Imported {
        level,
        notes,
        pictures: BTreeMap::new(),
    })
}

/// A lamp of the game, which had them only while a level was being made: the
/// finished level has their light in pictures.
fn lamp<'a>(e: &Entity, named: &impl Fn(Option<&str>) -> Option<&'a Entity>) -> Option<Lamp> {
    let at = e.origin()?;
    let strength = e.number("light").or_else(|| e.number("_light"));
    let strength = strength.unwrap_or(300.0) as f32;
    if !(strength > 0.0 && strength.is_finite()) {
        return None;
    }
    let power = if e.flags() & 1 != 0 {
        // Its light goes down in a straight line. This gives as much half
        // way out.
        1.58e-6 * strength.powi(3)
    } else {
        // 7500 for each unit of strength, at one of its units away, is 4
        // times too much for a byte.
        0.1149 * strength
    };
    let color = e.get("_color").and_then(|c| {
        let c: Vec<f32> = c
            .split_whitespace()
            .filter_map(|n| n.parse().ok())
            .collect();
        let c: [f32; 3] = c.try_into().ok()?;
        let most = c.into_iter().fold(0.0, f32::max);
        let good = most > 0.0 && c.iter().all(|n| *n >= 0.0 && n.is_finite());
        good.then(|| c.map(|n| (n / most * 1000.0).round() / 1000.0))
    });
    let at_ours = ours(at);
    let mut out = Lamp {
        x: at_ours.x,
        y: at_ours.y,
        z: at_ours.z,
        color: color.unwrap_or([1.0; 3]),
        power: (power.clamp(0.01, 1e5) * 100.0).round() / 100.0,
        ..Lamp::default()
    };
    let target = named(e.get("target")).and_then(Entity::origin);
    if let Some(way) = target.map(|t| t - at).filter(|w| w.length() > 1.0) {
        let radius = e.number("radius").filter(|r| *r > 0.0).unwrap_or(64.0);
        let one = |v: f64| ((v * 10.0).round() / 10.0) as f32;
        out.beam = one((radius / way.length()).atan().to_degrees() * 2.0).clamp(1.0, 180.0);
        out.facing = one(way.x.atan2(way.y).to_degrees().rem_euclid(360.0));
        out.pitch = one((way.z / way.length()).asin().to_degrees());
    }
    Some(out)
}

/// How high a jump pad can throw the feet before the head meets a ceiling.
/// A bump there would end the throw early.
fn under_ceilings(pad: &JumpPad, built: &Built, player: &Player) -> f32 {
    let mut to_y = pad.to_y;
    for part in [0.7, 0.85, 1.0, 1.15, 1.3] {
        let (v, top) = pad.launch(player.gravity);
        let t = top * part;
        let from = Vec3::new(pad.x, pad.y, pad.z);
        let feet = from + v * t - Vec3::Y * (player.gravity * t * t / 2.0);
        let low = Vec3::Y * (player.height * 0.5);
        let above = built
            .solids
            .iter()
            .filter(|s| s.role.collides())
            .filter_map(|s| ray_shape(&s.shape, feet - low, Vec3::Y))
            .filter(|t| *t > 0.0)
            .reduce(f32::min);
        if let Some(above) = above {
            let room = above - low.y - player.height - 0.1;
            // A beam far down is something to pass, not a ceiling.
            if room < 0.0 && pad.to_y + room > pad.y + (pad.to_y - pad.y) * 0.6 {
                to_y = to_y.min(pad.to_y + room);
            }
        }
    }
    to_y
}

/// Where the feet of a player are at the top of the throw of a jump pad.
///
/// The pad gives a speed that leads from its middle to `to`, and gives it for
/// as long as the player touches the pad. Many are slanted, so the player
/// goes up along them first, and leaves from their upper end.
fn top_of_throw(pad: &Model, to: DVec3) -> Option<DVec3> {
    const GRAVITY: f64 = 800.0;
    const TICK: f64 = 1.0 / 125.0;
    let (min, max) = pad.bounds.or_else(|| {
        let corners: Vec<DVec3> = pad
            .brushes
            .iter()
            .flat_map(|b| corners(&b.planes))
            .collect();
        let first = *corners.first()?;
        let grow = |(a, b): (DVec3, DVec3), p: &DVec3| (a.min(*p), b.max(*p));
        Some(corners.iter().fold((first, first), grow))
    })?;
    let middle = (min + max) / 2.0;
    let rise = to.z - middle.z;
    if rise <= 0.0 {
        return None;
    }
    let time = (2.0 * rise / GRAVITY).sqrt();
    let along = ((to - middle) / time).with_z(0.0);
    let speed = along + DVec3::Z * GRAVITY * time;
    // The player's box, from the feet.
    let (low, high) = (DVec3::new(-15.0, -15.0, 0.0), DVec3::new(15.0, 15.0, 56.0));
    let touches = |feet: DVec3| {
        let (a, b) = (feet + low, feet + high);
        a.cmplt(max).all()
            && b.cmpgt(min).all()
            && pad.brushes.iter().any(|brush| {
                brush.planes.iter().all(|(n, dist)| {
                    let nearest = DVec3::select(n.cmpgt(DVec3::ZERO), a, b);
                    n.dot(nearest) <= *dist
                })
            })
    };
    // Walks in from behind. Onto a flat one, to its middle.
    let floor = middle.with_z(min.z);
    let mut feet = floor;
    if max.z - min.z > 16.0
        && let Some(way) = along.try_normalize()
    {
        let far = (max - min).length() + 32.0;
        let from = (0..=far as usize).map(|i| floor - way * (far - i as f64));
        feet = from.into_iter().find(|p| touches(*p)).unwrap_or(floor);
    }
    for _ in 0..500 {
        if !touches(feet) {
            break;
        }
        feet += speed * TICK;
    }
    Some(feet + along * time + DVec3::Z * rise)
}

/// Moves to and fro too fast to be more than a trembling thing.
fn shakes(e: &Entity) -> bool {
    e.class() == "func_bobbing" && e.number("speed").is_some_and(|s| s > 0.0 && s < 1.5)
}

/// Where a moving part starts and ends (the middle of its bottom), how long
/// one way takes and how long it waits.
fn lift_way<'a>(
    class: &str,
    e: &Entity,
    from: Vec3,
    b: &Aabb,
    named: &dyn Fn(Option<&str>) -> Option<&'a Entity>,
) -> Option<(Vec3, Vec3, f32, f32)> {
    match class {
        // Drawn at the top; it starts at the bottom.
        "func_plat" => {
            let lip = e.number("lip").unwrap_or(8.0);
            let down = e
                .number("height")
                .map(metres)
                .unwrap_or(b.size().y - metres(lip));
            if down <= 0.05 {
                return None;
            }
            let speed = metres(e.number("speed").filter(|s| *s > 0.0).unwrap_or(200.0));
            let wait = e.number("wait").filter(|w| *w > 0.0).unwrap_or(1.0) as f32;
            Some((from - Vec3::Y * down, from, tidy(down / speed), wait + 0.5))
        }
        // To and fro around where it is drawn.
        "func_bobbing" => {
            let far = metres(e.number("height").filter(|h| *h != 0.0).unwrap_or(32.0));
            let axis = match e.flags() {
                f if f & 1 != 0 => Vec3::X,
                f if f & 2 != 0 => Vec3::NEG_Z,
                _ => Vec3::Y,
            };
            let there_and_back = e.number("speed").filter(|s| *s > 0.0).unwrap_or(4.0) as f32;
            let way = axis * far.abs();
            // It slows down and turns at both ends.
            let one_way = there_and_back / 2.0;
            let wait = tidy(one_way * 0.15);
            Some((from - way, from + way, tidy(one_way - wait), wait))
        }
        // Along marks. Only the first two are used.
        _ => {
            let one = named(e.get("target"))?;
            let two = named(one.get("target"))?;
            // The marks say where the train's own middle goes.
            let by = ours(e.origin().unwrap_or_default());
            let at = |m: &Entity| from - by + ours(m.origin().unwrap_or_default());
            let (a, b) = (at(one), at(two));
            let speed = metres(e.number("speed").filter(|s| *s > 0.0).unwrap_or(100.0));
            let seconds = tidy(a.distance(b) / speed);
            (seconds > 0.05).then_some((a, b, seconds, 0.5))
        }
    }
}

/// The game writes colours into texts as ^1, ^2.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '^' {
            chars.next();
        } else {
            out.push(c);
        }
    }
    out.trim().to_string()
}

/// Storeys, from the heights that players and items are at: a new one where
/// they are more than a storey over the last.
fn floors(mut heights: Vec<f32>) -> Vec<Floor> {
    const STOREY: f32 = 4.0;
    heights.sort_by(f32::total_cmp);
    let mut out: Vec<Floor> = Vec::new();
    let mut base = f32::NEG_INFINITY;
    for y in heights {
        if y > base + STOREY {
            base = y;
            out.push(Floor {
                name: format!("Level {}", out.len() + 1),
                // Under the slab they stand on, so that it counts as part of
                // this floor.
                y: ((y - 1.0) * 100.0).round() / 100.0,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests;

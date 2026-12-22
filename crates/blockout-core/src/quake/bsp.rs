//! Finished levels (`.bsp`): a list of tables, "lumps", in one file.

use std::rc::Rc;

use anyhow::{Context as _, Result, bail};
use glam::DVec3;

use super::{Entity, Model, Plane, Raw, RawBrush, RawPatch, RawSide, Stuff, map};
use crate::level::Role;

const ENTITIES: usize = 0;
const SHADERS: usize = 1;
const PLANES: usize = 2;
const MODELS: usize = 7;
const BRUSHES: usize = 8;
const SIDES: usize = 9;
const VERTICES: usize = 10;
const FACES: usize = 13;

// What a surface is made of, as the game's own code numbers it.
const SOLID: u32 = 0x1;
const LAVA: u32 = 0x8;
const SLIME: u32 = 0x10;
const WATER: u32 = 0x20;
const PLAYER_CLIP: u32 = 0x1_0000;
const FOG: u32 = 0x40;
const SKY: u32 = 0x4;
const NO_DRAW: u32 = 0x80;
const NOT_SOLID: u32 = 0x4000;

struct Table<'a> {
    bytes: &'a [u8],
    row: usize,
}

impl Table<'_> {
    fn len(&self) -> usize {
        self.bytes.len() / self.row
    }

    fn word(&self, row: usize, at: usize) -> Result<[u8; 4]> {
        let i = row
            .checked_mul(self.row)
            .and_then(|r| r.checked_add(at * 4))
            .context("the file is damaged")?;
        let b = self.bytes.get(i..i + 4);
        Ok(b.context("the file is damaged")?.try_into()?)
    }

    fn int(&self, row: usize, at: usize) -> Result<usize> {
        let v = i32::from_le_bytes(self.word(row, at)?);
        usize::try_from(v).context("the file is damaged")
    }

    fn flags(&self, row: usize, at: usize) -> Result<u32> {
        Ok(u32::from_le_bytes(self.word(row, at)?))
    }

    fn number(&self, row: usize, at: usize) -> Result<f64> {
        let v = f64::from(f32::from_le_bytes(self.word(row, at)?));
        if !v.is_finite() {
            bail!("the file is damaged");
        }
        Ok(v)
    }

    /// A name of up to 64 letters at the start of a row.
    fn name(&self, row: usize) -> Rc<str> {
        let b = self.bytes.get(row * self.row..).unwrap_or(&[]);
        let b = &b[..b.len().min(64)];
        let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
        String::from_utf8_lossy(&b[..end])
            .to_ascii_lowercase()
            .into()
    }

    fn vector(&self, row: usize, at: usize) -> Result<DVec3> {
        let f = |k| -> Result<f64> { Ok(f32::from_le_bytes(self.word(row, at + k)?).into()) };
        let v = DVec3::new(f(0)?, f(1)?, f(2)?);
        if !v.is_finite() {
            bail!("the file is damaged");
        }
        Ok(v)
    }
}

/// A flat surface as the game draws it. Brushes only say which look is on
/// a side, not how the picture lies on it; that is here.
struct Drawn {
    shader: usize,
    normal: DVec3,
    corners: Vec<DVec3>,
    u: Plane,
    v: Plane,
}

/// How a value goes on over a plane, from what it is at three places.
fn over(p: [DVec3; 3], at: [f64; 3], normal: DVec3) -> Option<Plane> {
    let (a, b) = (p[1] - p[0], p[2] - p[0]);
    let size = normal.dot(a.cross(b));
    if size.abs() < 1e-6 {
        return None;
    }
    let along = (b.cross(normal) * (at[1] - at[0]) + normal.cross(a) * (at[2] - at[0])) / size;
    Some((along, at[0] - along.dot(p[0])))
}

fn area(corners: &[DVec3]) -> f64 {
    let Some(first) = corners.first() else {
        return 0.0;
    };
    let fan = corners
        .windows(2)
        .map(|w| (w[0] - first).cross(w[1] - first));
    fan.sum::<DVec3>().length() / 2.0
}

/// The part of a flat polygon inside a plane.
fn inside(corners: &[DVec3], (n, d): Plane) -> Vec<DVec3> {
    let mut out = Vec::with_capacity(corners.len() + 1);
    for (i, a) in corners.iter().enumerate() {
        let b = &corners[(i + 1) % corners.len()];
        let (da, db) = (d - n.dot(*a), d - n.dot(*b));
        if da >= 0.0 {
            out.push(*a);
        }
        if (da > 0.0 && db < 0.0) || (da < 0.0 && db > 0.0) {
            out.push(a.lerp(*b, da / (da - db)));
        }
    }
    out
}

/// The look of a side of a brush: from the drawn surface that covers most
/// of it, if any does.
fn side(planes: &[Plane], i: usize, shader: usize, drawn: &[Drawn]) -> Option<(usize, f64)> {
    let (n, d) = planes[i];
    let mut best: Option<(usize, f64)> = None;
    for (k, f) in drawn.iter().enumerate() {
        if f.normal.dot(n) < 0.9999 || (n.dot(f.corners[0]) - d).abs() > 0.2 {
            continue;
        }
        let mut part = f.corners.clone();
        for (j, p) in planes.iter().enumerate() {
            if j != i && !part.is_empty() {
                part = inside(&part, *p);
            }
        }
        // The look the brush itself names comes before any other.
        let size = area(&part);
        let score = if f.shader == shader { size * 1e3 } else { size };
        if size > 1.0 && best.is_none_or(|(_, s)| score > s) {
            best = Some((k, score));
        }
    }
    best
}

pub(super) fn read(bytes: &[u8]) -> Result<Raw> {
    if !bytes.starts_with(b"IBSP") {
        bail!("not a level of Quake III Arena");
    }
    let header = Table { bytes, row: 4 };
    let version = header.int(1, 0)?;
    // 47 is the same with one more table, from the Team Arena time.
    if !(46..=47).contains(&version) {
        bail!("this is version {version} of the format; Quake III Arena has 46");
    }
    let lump = |i: usize, row: usize| -> Result<Table> {
        let (at, len) = (header.int(2 + i * 2, 0)?, header.int(3 + i * 2, 0)?);
        let end = at.checked_add(len).context("the file is damaged")?;
        let bytes = bytes.get(at..end).context("the file is cut short")?;
        Ok(Table { bytes, row })
    };
    let shaders = lump(SHADERS, 72)?;
    let planes = lump(PLANES, 16)?;
    let models = lump(MODELS, 40)?;
    let brushes = lump(BRUSHES, 12)?;
    let sides = lump(SIDES, 8)?;
    let vertices = lump(VERTICES, 44)?;
    let faces = lump(FACES, 104)?;

    let surface = |shader: usize| shaders.flags(shader, 16);
    let contents = |shader: usize| shaders.flags(shader, 17);

    let names: Vec<Rc<str>> = (0..shaders.len()).map(|i| shaders.name(i)).collect();
    let seen = |shader: usize| -> Result<bool> { Ok(surface(shader)? & (SKY | NO_DRAW) == 0) };
    let picture =
        |v: usize| -> Result<[f64; 2]> { Ok([vertices.number(v, 3)?, vertices.number(v, 4)?]) };
    let flat = |i: usize| -> Result<Option<Drawn>> {
        let shader = faces.int(i, 0)?;
        if faces.int(i, 2)? != 1 || !seen(shader)? {
            return Ok(None);
        }
        let (first, count) = (faces.int(i, 3)?, faces.int(i, 4)?);
        if !(3..=1024).contains(&count) {
            return Ok(None);
        }
        let all = first..first.saturating_add(count);
        let corners: Vec<DVec3> = all
            .clone()
            .map(|v| vertices.vector(v, 0))
            .collect::<Result<_>>()?;
        let st: Vec<[f64; 2]> = all.map(picture).collect::<Result<_>>()?;
        let normal = faces.vector(i, 21)?.normalize_or_zero();
        // The three corners that are furthest from being in a line.
        let far = |from: DVec3| {
            let d = |k: &usize| corners[*k].distance_squared(from);
            (0..count).max_by(|a, b| d(a).total_cmp(&d(b)))
        };
        let (Some(a), Some(b)) = (
            far(corners[0]),
            far(corners[0]).and_then(|a| far(corners[a])),
        ) else {
            return Ok(None);
        };
        let wide = |k: &usize| {
            (corners[a] - corners[b])
                .cross(corners[*k] - corners[b])
                .length()
        };
        let Some(c) = (0..count).max_by(|x, y| wide(x).total_cmp(&wide(y))) else {
            return Ok(None);
        };
        let three = [a, b, c];
        let axis = |k: usize| over(three.map(|i| corners[i]), three.map(|i| st[i][k]), normal);
        let (Some(u), Some(v)) = (axis(0), axis(1)) else {
            return Ok(None);
        };
        Ok(Some(Drawn {
            shader,
            normal,
            corners,
            u,
            v,
        }))
    };

    let brush = |i: usize, drawn: &[Drawn]| -> Result<RawBrush> {
        let (first, count) = (brushes.int(i, 0)?, brushes.int(i, 1)?);
        let c = contents(brushes.int(i, 2)?)?;
        let mut sky = false;
        let mut around = Vec::with_capacity(count.min(1024));
        let mut looks = Vec::with_capacity(count.min(1024));
        for s in first..first.saturating_add(count) {
            let p = sides.int(s, 0)?;
            sky |= surface(sides.int(s, 1)?)? & SKY != 0;
            let dist = f32::from_le_bytes(planes.word(p, 3)?);
            around.push((planes.vector(p, 0)?, f64::from(dist)));
            looks.push(sides.int(s, 1)?);
        }
        let stuff = if c & SOLID != 0 && sky {
            Stuff::Nothing
        } else if c & SOLID != 0 {
            Stuff::Is(Role::Solid)
        } else if c & (LAVA | SLIME) != 0 {
            Stuff::Is(Role::Danger)
        } else if c & WATER != 0 {
            Stuff::Is(Role::Water)
        } else if c & PLAYER_CLIP != 0 {
            Stuff::Is(Role::Blocker)
        } else {
            Stuff::Nothing
        };
        // What it says it is made of, where the game never shows it.
        let named = looks
            .iter()
            .filter_map(|l| names.get(*l))
            .find(|n| n.starts_with("textures/") && !n.starts_with("textures/common/"))
            .cloned();
        let mut dressed = Vec::new();
        if stuff != Stuff::Is(Role::Blocker) && c & FOG == 0 {
            for (i, look) in looks.into_iter().enumerate() {
                // Places such as a trigger touch floors that are not theirs.
                let own = |k: usize| stuff != Stuff::Nothing || drawn[k].shader == look;
                if let Some((k, score)) = side(&around, i, look, drawn).filter(|s| own(s.0)) {
                    let d = &drawn[k];
                    dressed.push(RawSide {
                        shader: names[d.shader].clone(),
                        normal: around[i].0,
                        u: d.u,
                        v: d.v,
                        area: if d.shader == look { score / 1e3 } else { score },
                    });
                }
            }
        }
        // Flames, beams and banners: nothing to bump into, only to see.
        let stuff = match stuff {
            Stuff::Nothing if !dressed.is_empty() => Stuff::Is(Role::Deco),
            other => other,
        };
        Ok(RawBrush {
            planes: around,
            stuff,
            sides: dressed,
            named,
        })
    };
    let patch = |i: usize| -> Result<Option<RawPatch>> {
        if faces.int(i, 2)? != 2 {
            return Ok(None);
        }
        let shader = faces.int(i, 0)?;
        let (s, c) = (surface(shader)?, contents(shader)?);
        if s & (SKY | NO_DRAW) != 0 {
            return Ok(None);
        }
        let solid = c & SOLID != 0 && s & NOT_SOLID == 0;
        let (first, width, height) = (faces.int(i, 3)?, faces.int(i, 24)?, faces.int(i, 25)?);
        let count = width.saturating_mul(height);
        if width < 3 || height < 3 || width % 2 == 0 || height % 2 == 0 || count > vertices.len() {
            return Ok(None);
        }
        let points = (first..first.saturating_add(count))
            .map(|v| vertices.vector(v, 0))
            .collect::<Result<_>>()?;
        Ok(Some(RawPatch {
            width,
            points,
            stuff: Stuff::Is(if solid { Role::Solid } else { Role::Deco }),
            look: Some((
                names[shader].clone(),
                (first..first.saturating_add(count))
                    .map(picture)
                    .collect::<Result<_>>()?,
            )),
        }))
    };

    let mut raw = Raw::default();
    for m in 0..models.len() {
        let (face, n_faces) = (models.int(m, 6)?, models.int(m, 7)?);
        let (first, count) = (models.int(m, 8)?, models.int(m, 9)?);
        let mut model = Model {
            bounds: Some((models.vector(m, 0)?, models.vector(m, 3)?)),
            ..Model::default()
        };
        let mut drawn = Vec::new();
        for f in face..face.saturating_add(n_faces) {
            drawn.extend(flat(f)?);
        }
        for b in first..first.saturating_add(count) {
            model.brushes.push(brush(b, &drawn)?);
        }
        for f in face..face.saturating_add(n_faces) {
            model.patches.extend(patch(f)?);
        }
        raw.models.push(model);
    }

    let text = lump(ENTITIES, 1)?.bytes;
    let text = String::from_utf8_lossy(text);
    let listed = map::read(text.trim_end_matches('\0'))?;
    for (i, e) in listed.entities.into_iter().enumerate() {
        // "*3" is the fourth table row.
        let model = e
            .get("model")
            .and_then(|m| m.strip_prefix('*')?.parse().ok());
        raw.entities.push(Entity {
            model: if i == 0 { Some(0) } else { model },
            fields: e.fields,
        });
    }
    Ok(raw)
}

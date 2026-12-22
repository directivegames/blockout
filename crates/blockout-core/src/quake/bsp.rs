//! Finished levels (`.bsp`): a list of tables, "lumps", in one file.

use anyhow::{Context as _, Result, bail};
use glam::DVec3;

use super::{Entity, Model, Raw, RawBrush, RawPatch, Stuff, map};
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

    fn vector(&self, row: usize, at: usize) -> Result<DVec3> {
        let f = |k| -> Result<f64> { Ok(f32::from_le_bytes(self.word(row, at + k)?).into()) };
        let v = DVec3::new(f(0)?, f(1)?, f(2)?);
        if !v.is_finite() {
            bail!("the file is damaged");
        }
        Ok(v)
    }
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

    let brush = |i: usize| -> Result<RawBrush> {
        let (first, count) = (brushes.int(i, 0)?, brushes.int(i, 1)?);
        let c = contents(brushes.int(i, 2)?)?;
        let mut sky = false;
        let mut around = Vec::with_capacity(count.min(1024));
        for s in first..first.saturating_add(count) {
            let p = sides.int(s, 0)?;
            sky |= surface(sides.int(s, 1)?)? & SKY != 0;
            let dist = f32::from_le_bytes(planes.word(p, 3)?);
            around.push((planes.vector(p, 0)?, f64::from(dist)));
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
        Ok(RawBrush {
            planes: around,
            stuff,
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
        for b in first..first.saturating_add(count) {
            model.brushes.push(brush(b)?);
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

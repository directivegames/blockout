//! How surfaces look: materials, how they lie on the sides of a piece, and
//! where their pictures are. A level needs none of it: a piece without a
//! material has the colour of its role.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use glam::{Vec3, Vec4};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::geom::{Mesh, Part, Solid};
use crate::level::{Level, Piece};

/// The largest picture file read, in bytes.
const LARGEST: u64 = 64 << 20;

/// What of a surface can be seen through.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum See {
    /// Nothing.
    #[default]
    Solid,
    /// Holes, where the picture is see-through: grates, fences.
    Cutout,
    /// All of it, as much as the picture says: glass, water.
    Blend,
    /// Only light, added to what is behind it: flames, beams.
    Add,
}

/// The look of a surface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Material {
    pub name: String,
    /// A `.png` or `.jpg` file, from the folder of the level file, such as
    /// `textures/brick.jpg`. Empty: only the colour.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub image: String,
    /// Tints the picture: red, green, blue from 0 to 1.
    pub color: [f32; 3],
    /// Makes it lighter (over 1) or darker.
    pub bright: f32,
    /// How many metres the picture covers, where a side does not say how it
    /// lies.
    pub size: f32,
    /// 0 is a mirror, 1 is chalk.
    pub rough: f32,
    /// 1 for bare metal.
    pub metal: f32,
    /// The see-through channel of the picture says where it shines.
    #[serde(skip_serializing_if = "is_false")]
    pub gloss: bool,
    /// How much light it gives off: 0 for none.
    pub glow: f32,
    /// How much it lights what is around it, for each square metre: the
    /// `power` of a lamp of that size. 0 for none. `glow` is only how bright
    /// it looks itself.
    #[serde(skip_serializing_if = "is_zero")]
    pub light: f32,
    /// A picture of the parts that give off light. Empty: all of it does.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub glow_image: String,
    pub see: See,
    /// With `blend`, how much it hides of what is behind it, from 0 to 1.
    #[serde(skip_serializing_if = "is_one")]
    pub cover: f32,
    /// How far the picture moves in a second, in widths and heights of it.
    #[serde(skip_serializing_if = "still")]
    pub scroll: [f32; 2],
    /// The same for `glow_image`.
    #[serde(skip_serializing_if = "still")]
    pub glow_scroll: [f32; 2],
}

fn is_false(b: &bool) -> bool {
    !b
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

fn still(v: &[f32; 2]) -> bool {
    *v == [0.0; 2]
}

impl Default for Material {
    fn default() -> Self {
        Self {
            name: String::new(),
            image: String::new(),
            color: [1.0; 3],
            bright: 1.0,
            size: 2.0,
            rough: 0.8,
            metal: 0.0,
            gloss: false,
            glow: 0.0,
            light: 0.0,
            glow_image: String::new(),
            see: See::Solid,
            cover: 1.0,
            scroll: [0.0; 2],
            glow_scroll: [0.0; 2],
        }
    }
}

impl Material {
    /// The pictures it needs.
    pub fn images(&self) -> impl Iterator<Item = &str> {
        let all = [self.image.as_str(), self.glow_image.as_str()];
        all.into_iter().filter(|i| !i.is_empty())
    }
}

/// A material on a side of a piece, or on all of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Skin {
    /// The name of the material. Empty: the side is not drawn.
    pub material: String,
    /// The side that faces this way, as [x, y, z]: `[0, 1, 0]` is the top.
    /// Without it, every side that no other entry names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<[f32; 3]>,
    /// How the picture lies on it, as [a, b, c, d]: at a place [x, y, z]
    /// measured from the piece's own position, a x + b y + c z + d is how
    /// far across the picture it is, in widths of it. Without `u` and `v` the
    /// picture lies straight and is as large as the material says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub u: Option<[f32; 4]>,
    /// The same, down the picture, in heights of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub v: Option<[f32; 4]>,
}

/// How near a side must face to where a skin says: about 8 degrees.
const SAME_WAY: f32 = 0.99;

/// The skin for a side that faces `n`, and whether it names that side.
pub fn skin_for(skins: &[Skin], n: Vec3) -> Option<(&Skin, bool)> {
    let toward = |s: &Skin| Some(Vec3::from(s.to?).normalize_or_zero().dot(n));
    let named = skins
        .iter()
        .filter_map(|s| Some((s, toward(s)?)))
        .filter(|(_, d)| *d > SAME_WAY)
        .max_by(|a, b| a.1.total_cmp(&b.1));
    match named {
        Some((s, _)) => Some((s, true)),
        None => Some((skins.iter().find(|s| s.to.is_none())?, false)),
    }
}

/// Where a picture that covers `size` metres is at `p`, on a side that
/// faces `n`, lying straight: up is up on walls, and north on floors.
fn straight(p: Vec3, n: Vec3, size: f32) -> [f32; 2] {
    let a = n.abs();
    let (u, v) = if a.y >= a.x.max(a.z) {
        (p.x, p.z)
    } else if a.x > a.z {
        (-p.z * n.x.signum(), -p.y)
    } else {
        (p.x * n.z.signum(), -p.y)
    };
    [u / size, v / size]
}

/// Triangles that share a material, or have none.
#[derive(Debug, Clone, Default)]
pub struct Dressed {
    /// An index into [`Level::materials`].
    pub material: Option<usize>,
    pub mesh: Mesh,
    /// Where on the picture each corner is.
    pub uv: Vec<[f32; 2]>,
}

/// A side the skins do not name goes this far into the piece, in metres.
/// Such sides are mostly out of sight, right behind a side of another piece
/// that has a picture, and the two would flicker.
const BEHIND: f32 = 0.004;

/// Whether a piece is nothing but light, such as a beam.
pub fn only_light(level: &Level, names: &BTreeMap<&str, usize>, piece: &Piece) -> bool {
    let mut all = piece.materials().peekable();
    all.peek().is_some()
        && all.all(|m| {
            let m = names.get(m).map(|m| &level.materials[*m]);
            m.is_some_and(|m| m.see == See::Add)
        })
}

/// The names of a level's materials, for [`dress`].
pub fn by_name(level: &Level) -> BTreeMap<&str, usize> {
    let names = level.materials.iter().map(|m| m.name.as_str());
    names.zip(0..).collect()
}

/// The sides of a shape, by material. A curve with a material is drawn whole
/// by [`crate::hull::curve_sheet`] instead.
pub fn dress(level: &Level, names: &BTreeMap<&str, usize>, solid: &Solid) -> Vec<Dressed> {
    let mut mesh = Mesh::default();
    solid.shape.mesh(&mut mesh);
    let piece = level.pieces.get(solid.piece);
    let skins = piece.map_or(&[][..], Piece::skins);
    if skins.is_empty() || solid.part == Part::Lift {
        return vec![Dressed {
            uv: vec![[0.0; 2]; mesh.positions.len()],
            mesh,
            material: None,
        }];
    }
    let base = Vec3::from(piece.and_then(Piece::position).unwrap_or_default());
    let some_named = skins.iter().any(|s| s.to.is_some());
    let mut out: Vec<Dressed> = Vec::new();
    // The corners of a side share no corner with another side.
    let mut moved: Vec<Option<(usize, u32)>> = vec![None; mesh.positions.len()];
    for t in mesh.indices.chunks(3) {
        let n = Vec3::from(mesh.normals[t[0] as usize]);
        let skin = skin_for(skins, n);
        if skin.is_some_and(|(s, _)| s.material.is_empty()) {
            continue;
        }
        let material = skin.and_then(|(s, _)| names.get(s.material.as_str()).copied());
        let at = match out.iter().position(|d| d.material == material) {
            Some(i) => i,
            None => {
                out.push(Dressed {
                    material,
                    ..Dressed::default()
                });
                out.len() - 1
            }
        };
        for &i in t {
            let corner = match moved[i as usize] {
                Some((to, k)) if to == at => k,
                _ => {
                    let d = &mut out[at];
                    let p = Vec3::from(mesh.positions[i as usize]);
                    let local = p - base;
                    let uv = match skin {
                        Some((s, _)) => {
                            let size = material.map_or(1.0, |m| level.materials[m].size);
                            let plain = straight(p, n, size);
                            let on = |axis: Option<[f32; 4]>, plain: f32| {
                                axis.map_or(plain, |a| Vec4::from(a).dot(local.extend(1.0)))
                            };
                            [on(s.u, plain[0]), on(s.v, plain[1])]
                        }
                        None => [0.0; 2],
                    };
                    let hidden = some_named && !skin.is_some_and(|(_, named)| named);
                    let p = if hidden { p - n * BEHIND } else { p };
                    d.mesh.positions.push(p.to_array());
                    d.mesh.normals.push(n.to_array());
                    d.uv.push(uv);
                    let k = d.uv.len() as u32 - 1;
                    moved[i as usize] = Some((at, k));
                    k
                }
            };
            out[at].mesh.indices.push(corner);
        }
    }
    out
}

/// A picture's name must stay in the level's folder: a level from someone
/// else must not make this read or write files elsewhere.
fn check_image(name: &str) -> Result<()> {
    let bad_part = |p: &str| p.is_empty() || p == "." || p == ".." || p.ends_with(['.', ' ']);
    if name.contains(['\\', ':', '\0']) || name.split('/').any(bad_part) {
        bail!(
            "the picture {name:?} must be a path inside the level's folder, such as textures/brick.png"
        );
    }
    let lower = name.to_ascii_lowercase();
    if ![".png", ".jpg", ".jpeg"].iter().any(|e| lower.ends_with(e)) {
        bail!("the picture {name:?} must be a .png or a .jpg file");
    }
    Ok(())
}

/// The part of [`Level::validate`] about materials.
pub(crate) fn validate(level: &Level) -> Result<()> {
    let names = by_name(level);
    if names.len() < level.materials.len() {
        let twice = level.materials.iter().enumerate();
        let twice = twice.filter(|(i, m)| names[m.name.as_str()] != *i);
        let twice: Vec<&str> = twice.map(|(_, m)| m.name.as_str()).collect();
        bail!("two materials are named {:?}", twice[0]);
    }
    for m in &level.materials {
        let what = || format!("material {:?}", m.name);
        if m.name.is_empty() {
            bail!("a material has no name");
        }
        for i in m.images() {
            check_image(i).with_context(what)?;
        }
        if !(m.size > 0.0 && m.size.is_finite()) {
            bail!("{}: size must be more than 0 (it is {})", what(), m.size);
        }
        let numbers = [m.bright, m.rough, m.metal, m.glow, m.light, m.cover];
        let numbers = numbers.iter().chain(&m.color);
        if let Some(n) = numbers.copied().find(|n| !(*n >= 0.0 && n.is_finite())) {
            bail!("{}: {n} must be 0 or more", what());
        }
        if !m.scroll.iter().chain(&m.glow_scroll).all(|n| n.is_finite()) {
            bail!("{}: scroll is not a number", what());
        }
    }
    for p in &level.pieces {
        let known = |material: &str| {
            if names.contains_key(material) {
                return Ok(());
            }
            bail!(
                "{}: no material is named {material:?} (add it with set_material)",
                p.name()
            )
        };
        for s in p.skins() {
            if !s.material.is_empty() {
                known(&s.material)?;
            }
            let numbers = s.to.iter().flatten();
            let mut numbers = numbers.chain(s.u.iter().chain(&s.v).flatten());
            if !numbers.all(|v| v.is_finite()) {
                bail!("{}: a number of a skin is not a number", p.name());
            }
        }
        if let Piece::Curve(c) = p {
            if !c.material.is_empty() {
                known(&c.material)?;
            }
            if !(c.uv.is_empty() || c.uv.len() == c.points.len()) {
                bail!(
                    "{}: uv needs one entry for each of the {} points, or none (it has {})",
                    c.name,
                    c.points.len(),
                    c.uv.len()
                );
            }
            if !c.uv.iter().flatten().all(|v| v.is_finite()) {
                bail!("{}: a number of uv is not a number", c.name);
            }
        }
    }
    Ok(())
}

/// Where a level's pictures come from: files in its folder, or, for a level
/// that is not saved yet, kept here.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pictures {
    pub folder: Option<PathBuf>,
    /// By the names the materials use.
    pub kept: BTreeMap<String, Vec<u8>>,
}

impl Pictures {
    /// Those beside the level file `path`.
    pub fn beside(path: &Path) -> Self {
        Self {
            folder: Some(path.parent().unwrap_or(Path::new("")).to_path_buf()),
            kept: BTreeMap::new(),
        }
    }

    /// The file of a picture that is not kept here.
    pub fn file(&self, name: &str) -> Option<PathBuf> {
        check_image(name).ok()?;
        Some(self.folder.as_ref()?.join(name))
    }

    /// The bytes of a picture file.
    pub fn read(&self, name: &str) -> Result<Vec<u8>> {
        if let Some(bytes) = self.kept.get(name) {
            return Ok(bytes.clone());
        }
        check_image(name)?;
        let path = self
            .file(name)
            .with_context(|| format!("the level is not saved, so {name} has no folder"))?;
        let size = std::fs::metadata(&path).with_context(|| path.display().to_string())?;
        if size.len() > LARGEST {
            bail!("{} is too large", path.display());
        }
        std::fs::read(&path).with_context(|| path.display().to_string())
    }

    /// Puts the pictures `level` uses beside the level file `path`, and
    /// gives how many it wrote. Files that are there already stay, unless
    /// `replace` is set and what is kept here differs.
    pub fn save(&self, level: &Level, path: &Path, replace: bool) -> Result<usize> {
        let to = Pictures::beside(path);
        let mut wrote = 0;
        let mut names: Vec<&str> = level.materials.iter().flat_map(|m| m.images()).collect();
        names.sort_unstable();
        names.dedup();
        for name in names {
            let Some(file) = to.file(name) else { continue };
            let kept = self.kept.get(name);
            if file.exists() {
                let same = |k: &Vec<u8>| std::fs::read(&file).is_ok_and(|have| have == *k);
                if !replace || kept.is_none_or(same) {
                    continue;
                }
            }
            // One that is missing here is missing there too.
            let Ok(bytes) = self.read(name) else { continue };
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir).with_context(|| dir.display().to_string())?;
            }
            std::fs::write(&file, bytes).with_context(|| file.display().to_string())?;
            wrote += 1;
        }
        Ok(wrote)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Command, apply};
    use crate::geom::build;
    use crate::level::{Block, Preset};

    fn level(skins: Vec<Skin>) -> Level {
        let mut l = Level::new("t", Preset::Fps);
        for name in ["brick", "tile"] {
            l.materials.push(Material {
                name: name.into(),
                image: format!("textures/{name}.png"),
                ..Material::default()
            });
        }
        l.pieces.push(Piece::Block(Block {
            name: "b".into(),
            x: 10.0,
            y: 1.0,
            w: 4.0,
            h: 3.0,
            d: 2.0,
            skins,
            ..Block::default()
        }));
        l
    }

    fn skin(material: &str, to: Option<[f32; 3]>) -> Skin {
        Skin {
            material: material.into(),
            to,
            ..Skin::default()
        }
    }

    #[test]
    fn the_top_can_have_another_material_than_the_sides() {
        let mut top = skin("tile", Some([0.0, 1.0, 0.0]));
        top.u = Some([0.5, 0.0, 0.0, 0.25]);
        top.v = Some([0.0, 0.0, 1.0, 0.0]);
        let l = level(vec![skin("brick", None), top]);
        l.validate().unwrap();
        let parts = dress(&l, &by_name(&l), &build(&l).solids[0]);
        let of = |m| parts.iter().find(|p| p.material == Some(m)).unwrap();
        assert_eq!(
            (of(0).mesh.indices.len(), of(1).mesh.indices.len()),
            (30, 6)
        );
        // The placement is measured from the piece, so it moves with it.
        for (p, uv) in of(1).mesh.positions.iter().zip(&of(1).uv) {
            assert_eq!(p[1], 4.0);
            assert_eq!(*uv, [(p[0] - 10.0) * 0.5 + 0.25, p[2]]);
        }
        // A picture of 2 m lies twice along 4 m.
        let across: Vec<f32> = of(0).uv.iter().map(|uv| uv[0]).collect();
        let (min, max) = across
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
        assert!(max - min >= 2.0);
    }

    #[test]
    fn materials_change_by_commands_and_leave_with_their_skins() {
        let mut l = level(vec![skin("brick", None)]);
        let set = |name: &str, bright| Command::SetMaterial {
            material: Material {
                name: name.into(),
                bright,
                ..Material::default()
            },
        };
        apply(&mut l, &set("new", 1.0)).unwrap();
        assert_eq!(l.materials.len(), 3);
        apply(&mut l, &set("brick", 2.0)).unwrap();
        assert_eq!((l.materials.len(), l.materials[0].bright), (3, 2.0));
        let gone = Command::RemoveMaterial {
            name: "brick".into(),
        };
        let done = apply(&mut l, &gone).unwrap();
        assert_eq!(done.changed, ["b"]);
        assert!(l.pieces[0].skins().is_empty());
        assert!(apply(&mut l, &gone).is_err());
        assert_eq!(Level::from_json(&l.to_json()).unwrap(), l);
    }

    #[test]
    fn a_side_can_be_left_out() {
        let mut l = level(vec![skin("brick", Some([1.0, 0.0, 0.0])), skin("", None)]);
        l.validate().unwrap();
        let parts = dress(&l, &by_name(&l), &build(&l).solids[0]);
        assert_eq!((parts.len(), parts[0].mesh.indices.len()), (1, 6));
        // Without its only material the piece is whole again.
        let gone = Command::RemoveMaterial {
            name: "brick".into(),
        };
        apply(&mut l, &gone).unwrap();
        assert!(l.pieces[0].skins().is_empty());
    }

    #[test]
    fn a_skin_without_its_material_is_refused() {
        let e = level(vec![skin("stone", None)]).validate().unwrap_err();
        assert!(e.to_string().contains("no material is named \"stone\""));
    }

    #[test]
    fn pictures_stay_inside_the_folder_of_the_level() {
        for bad in [
            "../secret.png",
            "/etc/a.png",
            "C:/a.png",
            "a\\..\\b.png",
            "textures/../../a.png",
            "textures/a.exe",
            "a//b.png",
        ] {
            let mut l = level(Vec::new());
            l.materials[0].image = bad.into();
            assert!(l.validate().is_err(), "{bad}");
            let p = Pictures::beside(Path::new("levels/a.blockout.json"));
            assert!(p.file(bad).is_none() && p.read(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn saving_puts_the_pictures_beside_the_level() {
        let dir = tempfile::tempdir().unwrap();
        let l = level(Vec::new());
        let mut have = Pictures::default();
        have.kept.insert("textures/brick.png".into(), vec![1, 2]);
        have.kept.insert("textures/unused.png".into(), vec![3]);
        let one = dir.path().join("one/a.blockout.json");
        assert_eq!(have.save(&l, &one, false).unwrap(), 1);
        assert_eq!(have.save(&l, &one, true).unwrap(), 0);
        let there = Pictures::beside(&one);
        assert_eq!(there.read("textures/brick.png").unwrap(), [1, 2]);
        assert!(!dir.path().join("one/textures/unused.png").exists());
        // From there to a third place.
        let two = dir.path().join("two/a.blockout.json");
        assert_eq!(there.save(&l, &two, false).unwrap(), 1);
    }
}

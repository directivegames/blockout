//! What the game's surfaces look like: its material scripts (`.shader`
//! files, layers of pictures and how they mix) and its pictures, found in
//! the `.pk3` files beside a level.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};

use super::zip::Zip;
use crate::material::{Material, See};

/// How a layer goes over the layers before it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Mix {
    /// Covers them.
    #[default]
    Cover,
    /// Adds its light to them.
    Add,
    /// Covers them as much as its see-through channel says.
    Blend,
    /// Makes them darker, or takes their colour.
    Tint,
    /// Makes them lighter where it is light itself.
    Lighten,
}

/// One layer of a material script.
#[derive(Debug, Clone, Default, PartialEq)]
struct Layer {
    image: String,
    mix: Mix,
    /// Its see-through channel makes holes.
    holes: bool,
    /// It mirrors the surroundings.
    mirror: bool,
    /// Its see-through channel says where it shines.
    gloss: bool,
    scale: [f64; 2],
    scroll: [f32; 2],
}

/// A material script, as far as it is used here.
#[derive(Debug, Clone, Default, PartialEq)]
struct Script {
    layers: Vec<Layer>,
    /// The picture the level editor shows.
    editor_image: String,
    /// How much it lights its surroundings, in the game's measure.
    light: f32,
    /// Shadows and lamps do not change it.
    unlit: bool,
    /// The player never sees it: sky, or nothing at all.
    unseen: bool,
}

/// The words of each line, without comments, brackets on their own.
fn lines(text: &str) -> impl Iterator<Item = Vec<String>> {
    text.lines().flat_map(|l| {
        let l = l.split("//").next().unwrap_or("").to_ascii_lowercase();
        let l = l.replace('{', "\n{\n").replace('}', "\n}\n");
        let words = |part: &str| -> Vec<String> {
            part.split_whitespace()
                .map(|w| w.trim_matches('"').replace('\\', "/"))
                .collect()
        };
        l.lines().map(words).collect::<Vec<_>>()
    })
}

/// Reads the scripts of one file, by name.
fn scripts(text: &str) -> Vec<(String, Script)> {
    let mut out = Vec::new();
    let mut depth = 0;
    let mut name = String::new();
    let mut now = Script::default();
    for words in lines(text) {
        let Some(first) = words.first().map(String::as_str) else {
            continue;
        };
        match (first, depth) {
            ("{", _) => {
                depth += 1;
                if depth == 2 {
                    now.layers.push(Layer {
                        scale: [1.0; 2],
                        ..Layer::default()
                    });
                }
            }
            ("}", _) => {
                depth = (depth - 1).max(0);
                if depth == 0 {
                    out.push((std::mem::take(&mut name), std::mem::take(&mut now)));
                }
            }
            (_, 0) => name = first.to_string(),
            (_, 1) => general(&mut now, &words),
            _ => {
                if let Some(l) = now.layers.last_mut() {
                    layer(l, &words);
                }
            }
        }
    }
    out
}

fn general(s: &mut Script, words: &[String]) {
    let word = |i: usize| words.get(i).map_or("", String::as_str);
    match (word(0), word(1)) {
        ("surfaceparm", "sky" | "nodraw") | ("skyparms", _) => s.unseen = true,
        ("surfaceparm", "nolightmap") => s.unlit = true,
        ("q3map_surfacelight", n) => {
            s.light = n.parse().ok().filter(|n| *n > 0.0).unwrap_or(0.0);
        }
        ("qer_editorimage", i) => s.editor_image = i.to_string(),
        _ => {}
    }
}

fn layer(l: &mut Layer, words: &[String]) {
    let word = |i: usize| words.get(i).map_or("", String::as_str);
    let number = |i: usize| word(i).parse::<f64>().ok().filter(|n| n.is_finite());
    match word(0) {
        "map" | "clampmap" => l.image = word(1).to_string(),
        // How many a second, then the pictures. Only the first is used.
        "animmap" => l.image = word(2).to_string(),
        "alphafunc" => l.holes = true,
        "alphagen" if word(1) == "lightingspecular" => l.gloss = true,
        "tcgen" if word(1) == "environment" => l.mirror = true,
        "blendfunc" => {
            l.mix = match (word(1), word(2)) {
                ("add", _) => Mix::Add,
                ("blend", _) => Mix::Blend,
                ("filter", _) => Mix::Tint,
                ("gl_one", "gl_zero") => Mix::Cover,
                ("gl_src_alpha", "gl_one_minus_src_alpha") => Mix::Blend,
                ("gl_dst_color", "gl_one") => Mix::Lighten,
                ("gl_dst_color", _) | (_, "gl_src_color" | "gl_one_minus_src_color") => Mix::Tint,
                (_, "gl_one") => Mix::Add,
                _ => Mix::Blend,
            }
        }
        "tcmod" => {
            if let (Some(a), Some(b)) = (number(2), number(3)) {
                match word(1) {
                    "scale" => {
                        l.scale[0] *= a;
                        l.scale[1] *= b;
                    }
                    "scroll" => {
                        l.scroll[0] += a as f32;
                        l.scroll[1] += b as f32;
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

/// A material of ours, and how much denser its picture lies than the level
/// says.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Look {
    pub material: Material,
    pub scale: [f64; 2],
}

/// The game draws its surfaces twice as light as their pictures.
const BRIGHT: f32 = 2.0;

impl Script {
    /// The layers that count, as one material. `file` gives a picture's file.
    fn look(&self, name: &str, file: &mut dyn FnMut(&str) -> Option<String>) -> Option<Look> {
        if self.unseen {
            return None;
        }
        // The light the game computed beforehand, and plain white.
        let pictures: Vec<&Layer> = self
            .layers
            .iter()
            .filter(|l| !l.image.is_empty() && !l.image.starts_with('$'))
            .collect();
        let flat = |l: &&&Layer| !l.mirror;
        // Nothing covers what is behind it.
        let through = self.layers.first().is_some_and(|l| l.mix != Mix::Cover);
        let of = |mix: Mix| pictures.iter().filter(flat).filter(move |l| l.mix == mix);
        let first = |mixes: [Mix; 4]| mixes.into_iter().find_map(|m| of(m).next());
        // What the surface itself is: the picture with its own name, else
        // the layer that hides the others. Fire that moves behind a layer
        // with holes is not it.
        let base = pictures
            .iter()
            .filter(flat)
            .find(|l| l.mix != Mix::Add && stem(&l.image) == name)
            .or_else(|| {
                of(Mix::Cover).find(|l| l.scroll != [0.0; 2])?;
                of(Mix::Blend).next_back()
            })
            .or_else(|| match through {
                true => first([Mix::Blend, Mix::Tint, Mix::Lighten, Mix::Add]),
                false => first([Mix::Cover, Mix::Tint, Mix::Blend, Mix::Lighten]),
            })
            .or_else(|| pictures.iter().find(flat))
            .or_else(|| pictures.first())
            .copied();
        // The game counts light in 255ths.
        let light = (self.light / 255.0 * 100.0).round() / 100.0;
        let Some(base) = base else {
            let image = file(&self.editor_image)?;
            let mut look = Look::plain(image);
            look.material.light = light;
            return Some(look);
        };
        let image = file(&base.image).or_else(|| file(&self.editor_image))?;
        let mut look = Look::plain(image);
        look.scale = base.scale;
        let m = &mut look.material;
        m.light = light;
        m.scroll = base.scroll;
        m.see = if base.holes {
            See::Cutout
        } else if !through {
            See::Solid
        } else if matches!(base.mix, Mix::Add | Mix::Lighten) {
            See::Add
        } else {
            See::Blend
        };
        if pictures.iter().any(|l| l.mirror) {
            (m.rough, m.metal) = (0.3, 0.6);
        }
        // Nothing doubles the light of these.
        if self.unlit || m.see == See::Add {
            m.bright = 1.0;
        }
        // Ripples on clear water, and what glass mirrors.
        if m.see == See::Add && (base.mix == Mix::Lighten || base.mirror) {
            m.bright = 0.35;
        }
        if base.mix == Mix::Tint && through {
            m.cover = 0.4;
        }
        if pictures.iter().any(|l| l.gloss && l.image == base.image) {
            m.gloss = true;
        }
        let glow = pictures.iter().find(|l| {
            l.mix == Mix::Add && !l.mirror && l.scale == base.scale && !std::ptr::eq(**l, base)
        });
        if let Some(l) = glow
            && m.see != See::Add
            && let Some(i) = file(&l.image)
        {
            m.glow_image = i;
            m.glow_scroll = l.scroll;
            m.glow = 1.0;
        } else if m.see != See::Add && (self.unlit || self.light > 0.0) {
            m.glow = if self.unlit { 0.8 } else { 0.5 };
        }
        Some(look)
    }
}

/// The name of a picture without its kind.
fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, end)) if !end.contains('/') => stem,
        _ => name,
    }
}

impl Look {
    fn plain(image: String) -> Self {
        Self {
            material: Material {
                image,
                bright: BRIGHT,
                size: 4.0,
                rough: 0.75,
                ..Material::default()
            },
            scale: [1.0; 2],
        }
    }
}

/// The game's `.pk3` files, with the scripts in them.
pub(super) struct Shelf {
    zips: Vec<Zip<File>>,
    /// Every file, in small letters: which zip it is in, and its name there.
    files: HashMap<String, (usize, String)>,
    scripts: HashMap<String, Script>,
    /// The pictures asked for, under the names they get.
    pub pictures: BTreeMap<String, Vec<u8>>,
}

impl Shelf {
    /// The `.pk3` files in the folder of the level, or in the one above it
    /// for a level that lies in `maps`. Those that cannot be read are left
    /// out: the level itself may still be fine.
    pub fn near(level: &Path) -> Self {
        let mut folder = level.parent().unwrap_or(Path::new("")).to_path_buf();
        if folder.as_os_str().is_empty() {
            folder = PathBuf::from(".");
        }
        let in_maps = folder
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("maps"));
        if in_maps && let Some(up) = folder.parent() {
            folder = up.to_path_buf();
        }
        let list = std::fs::read_dir(&folder).into_iter().flatten();
        let mut paths: Vec<PathBuf> = list
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| super::kind(p) == "pk3")
            .collect();
        paths.sort();
        let zips = paths.iter().filter_map(|p| super::open_zip(p).ok());
        Self::new(zips.collect())
    }

    fn new(zips: Vec<Zip<File>>) -> Self {
        let mut files = HashMap::new();
        // Later files replace earlier ones.
        for (i, zip) in zips.iter().enumerate() {
            for name in zip.names() {
                let small = name.to_ascii_lowercase().replace('\\', "/");
                files.insert(small, (i, name.to_string()));
            }
        }
        let mut out = Self {
            zips,
            files,
            scripts: HashMap::new(),
            pictures: BTreeMap::new(),
        };
        let mut names: Vec<String> = out.files.keys().cloned().collect();
        names.retain(|n| n.starts_with("scripts/") && n.ends_with(".shader"));
        names.sort();
        for n in names {
            if let Ok(bytes) = out.read(&n) {
                for (name, script) in scripts(&String::from_utf8_lossy(&bytes)) {
                    out.scripts.entry(name).or_insert(script);
                }
            }
        }
        out
    }

    fn read(&mut self, name: &str) -> Result<Vec<u8>> {
        let (zip, name) = self.files.get(name).context("no such file")?;
        self.zips[*zip].read(name)
    }

    /// Takes a picture off the shelf, and gives the name it gets. Scripts
    /// often name a `.tga` file that is a `.jpg` in the end.
    fn picture(&mut self, name: &str) -> Option<String> {
        let stem = stem(name);
        if stem.is_empty() {
            return None;
        }
        // Always in a folder of its own, away from the level files.
        let to = match stem.strip_prefix("textures/") {
            Some(_) => stem.to_string(),
            None => format!("textures/{stem}"),
        };
        for (from, end) in [("tga", "png"), ("jpg", "jpg")] {
            let out = format!("{to}.{end}");
            if self.pictures.contains_key(&out) {
                return Some(out);
            }
            let Ok(bytes) = self.read(&format!("{stem}.{from}")) else {
                continue;
            };
            let bytes = if from == "tga" {
                tga_to_png(&bytes)
            } else {
                Ok(bytes)
            };
            if let Ok(bytes) = bytes {
                self.pictures.insert(out.clone(), bytes);
                return Some(out);
            }
        }
        None
    }

    /// The look of the surface the level calls `name`, if the player sees
    /// it and its picture is here.
    pub fn look(&mut self, name: &str) -> Option<Look> {
        let small = name.to_ascii_lowercase().replace('\\', "/");
        let mut look = match self.scripts.get(&small).cloned() {
            Some(script) => script.look(&small, &mut |i| self.picture(i))?,
            None => Look::plain(self.picture(&small)?),
        };
        look.material.name = small
            .strip_prefix("textures/")
            .unwrap_or(&small)
            .to_string();
        Some(look)
    }
}

/// A `.tga` picture as a `.png`, which every program can show.
fn tga_to_png(b: &[u8]) -> Result<Vec<u8>> {
    let head: &[u8; 18] = b.first_chunk().context("the picture is cut short")?;
    let two = |at: usize| usize::from(u16::from_le_bytes([head[at], head[at + 1]]));
    let (width, height) = (two(12), two(14));
    let (packed, bytes) = match (head[2], head[16]) {
        (2, 24) => (false, 3),
        (2, 32) => (false, 4),
        (3, 8) => (false, 1),
        (10, 24) => (true, 3),
        (10, 32) => (true, 4),
        (11, 8) => (true, 1),
        (kind, bits) => bail!("a .tga picture of kind {kind} with {bits} bits"),
    };
    if head[1] != 0 || !(1..=8192).contains(&width) || !(1..=8192).contains(&height) {
        bail!("not a .tga picture this reads");
    }
    let mut rest = b.get(18 + usize::from(head[0])..).unwrap_or(&[]);
    let size = width * height * bytes;
    let mut take = |n: usize| -> Result<&[u8]> {
        let (now, later) = rest
            .split_at_checked(n)
            .context("the picture is cut short")?;
        rest = later;
        Ok(now)
    };
    let mut raw = Vec::with_capacity(size);
    if packed {
        while raw.len() < size {
            let c = take(1)?[0];
            let n = usize::from(c & 127) + 1;
            if c & 128 != 0 {
                let one = take(bytes)?;
                (0..n).for_each(|_| raw.extend_from_slice(one));
            } else {
                raw.extend_from_slice(take(n * bytes)?);
            }
        }
        raw.truncate(size);
    } else {
        raw.extend_from_slice(take(size)?);
    }
    // Blue comes first, and usually the lowest row.
    if bytes > 1 {
        raw.chunks_mut(bytes).for_each(|p| p.swap(0, 2));
    }
    if head[17] & 0x20 == 0 {
        let rows: Vec<&[u8]> = raw.chunks(width * bytes).rev().collect();
        raw = rows.concat();
    }
    let mut out = Vec::new();
    let mut png = png::Encoder::new(&mut out, width as u32, height as u32);
    png.set_color(match bytes {
        1 => png::ColorType::Grayscale,
        3 => png::ColorType::Rgb,
        _ => png::ColorType::Rgba,
    });
    png.set_depth(png::BitDepth::Eight);
    png.write_header()?.write_image_data(&raw)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(text: &str) -> Option<Look> {
        let all = scripts(text);
        assert_eq!(all.len(), 1, "{all:?}");
        all[0]
            .1
            .look(&all[0].0, &mut |i| (!i.is_empty()).then(|| i.to_string()))
    }

    #[test]
    fn a_lamp_glows_where_its_second_picture_says() {
        let l = look(
            "textures/a/lamp\n{\n\tq3map_surfacelight 1000 // bright\n\t{\n\t\tmap $lightmap\n\t\trgbGen identity\n\t}\n\t{\n\t\tmap textures/a/lamp.tga\n\t\tblendFunc GL_DST_COLOR GL_ZERO\n\t}\n\t{\n\t\tmap textures/a/lamp.blend.tga\n\t\tblendfunc GL_ONE GL_ONE\n\t\ttcMod scroll 0 -1.5\n\t}\n}\n",
        )
        .unwrap();
        let m = l.material;
        // It lights the room too.
        assert!((m.light - 1000.0 / 255.0).abs() < 0.01, "{}", m.light);
        assert_eq!(
            (m.image.as_str(), m.see),
            ("textures/a/lamp.tga", See::Solid)
        );
        assert_eq!(
            (m.glow_image.as_str(), m.glow),
            ("textures/a/lamp.blend.tga", 1.0)
        );
        assert_eq!((m.scroll, m.glow_scroll), ([0.0; 2], [0.0, -1.5]));
    }

    #[test]
    fn grates_have_holes_and_flames_are_only_light() {
        let grate = look("t/grate {\n cull none\n { map t/grate.tga\n alphaFunc GE128\n } { map $lightmap\n blendFunc filter\n } }").unwrap();
        assert_eq!(grate.material.see, See::Cutout);
        let flame = look("t/flame { surfaceparm nolightmap\n { animMap 10 t/f1.tga t/f2.tga\n blendFunc add\n } }").unwrap();
        assert_eq!((flame.material.see, flame.material.glow), (See::Add, 0.0));
        assert_eq!(flame.material.image, "t/f1.tga");
        let glass =
            look("t/glass { { map t/tint.tga\n blendFunc blend\n tcMod scale 2 3\n } }").unwrap();
        assert_eq!((glass.material.see, glass.scale), (See::Blend, [2.0, 3.0]));
    }

    #[test]
    fn clear_water_only_adds_its_ripples() {
        let l = look("t/water { surfaceparm water\n { map t/a.tga\n blendFunc GL_dst_color GL_one\n } { map $lightmap\n blendFunc GL_dst_color GL_zero\n } }").unwrap();
        assert_eq!((l.material.see, l.material.bright), (See::Add, 0.35));
        let fire = look("t/x { { map t/fire.tga\n tcMod scroll 0 1\n } { map t/ring.tga\n blendFunc blend\n } { map t/block.tga\n blendFunc blend\n } }").unwrap();
        assert_eq!(fire.material.image, "t/block.tga");
    }

    #[test]
    fn metal_over_a_mirror_shines_and_the_sky_is_not_a_surface() {
        let metal = look("t/m { { map t/env.tga\n tcGen environment\n } { map t/m.tga\n blendFunc blend\n } { map $lightmap\n blendFunc filter\n } }").unwrap();
        assert_eq!(metal.material.image, "t/m.tga");
        assert_eq!(
            (metal.material.metal, metal.material.see),
            (0.6, See::Solid)
        );
        let stone = look(
            "t/s { { map t/fire.tga\n tcMod scroll 0 1\n } { map t/s.tga\n blendFunc blend\n } }",
        )
        .unwrap();
        assert_eq!(
            (stone.material.image.as_str(), stone.material.see),
            ("t/s.tga", See::Solid)
        );
        assert!(look("t/sky { surfaceparm sky\n { map t/clouds.tga\n } }").is_none());
    }

    #[test]
    fn broken_scripts_and_pictures_do_no_harm() {
        for text in ["}}}{{{", "a { { map", "{ { } } }", "a { b { c { d } } } e"] {
            for (_, s) in scripts(text) {
                s.look("a", &mut |_| None);
            }
        }
        let mut tga = vec![0u8; 18];
        (tga[2], tga[12], tga[14], tga[16]) = (2, 2, 2, 32);
        for n in 0..16 {
            assert!(tga_to_png(&tga).is_err());
            tga.push(n * 10);
        }
        let png = tga_to_png(&tga).unwrap();
        let mut read = png::Decoder::new(&png[..]).read_info().unwrap();
        let mut px = [0; 16];
        read.next_frame(&mut px).unwrap();
        // The lowest row was first, and blue before red.
        assert_eq!(px[..4], [100, 90, 80, 110]);
        tga[2] = 10;
        assert!(tga_to_png(&tga[..20]).is_err());
    }
}

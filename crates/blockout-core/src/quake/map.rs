//! The level editor's files (`.map`): text, with an entity in each pair of
//! braces. The same text, without shapes, is inside a finished level.

use anyhow::{Context as _, Result, bail};
use glam::DVec3;

use super::{Entity, Model, Plane, Raw, RawBrush, RawPatch, Stuff, corners};
use crate::level::Role;

struct Tokens<'a> {
    rest: &'a str,
    line: usize,
}

impl<'a> Tokens<'a> {
    /// The next word, text in quotes or bracket.
    fn next(&mut self) -> Option<&'a str> {
        loop {
            let trimmed = self.rest.trim_start();
            self.skip(self.rest.len() - trimmed.len());
            if !trimmed.starts_with("//") {
                break;
            }
            self.skip(trimmed.find('\n').unwrap_or(trimmed.len()));
        }
        let s = self.rest;
        let first = s.chars().next()?;
        if first == '"' {
            let end = s[1..].find('"').map_or(s.len(), |i| i + 1);
            self.skip((end + 1).min(s.len()));
            return Some(&s[1..end]);
        }
        let len = if "(){}".contains(first) {
            1
        } else {
            s.find(|c: char| c.is_whitespace() || "()\"".contains(c))
                .unwrap_or(s.len())
        };
        self.skip(len);
        Some(&s[..len])
    }

    fn skip(&mut self, n: usize) {
        self.line += self.rest[..n].matches('\n').count();
        self.rest = &self.rest[n..];
    }

    fn peek(&self) -> Option<&'a str> {
        Tokens {
            rest: self.rest,
            line: self.line,
        }
        .next()
    }

    fn expect(&mut self, what: &str) -> Result<()> {
        match self.next() {
            Some(t) if t == what => Ok(()),
            t => bail!("{what:?} was expected, not {:?}", t.unwrap_or("the end")),
        }
    }

    fn number(&mut self) -> Result<f64> {
        let t = self.next().context("the file is cut short")?;
        let v: f64 = t
            .parse()
            .ok()
            .with_context(|| format!("{t:?} is not a number"))?;
        if !v.is_finite() {
            bail!("{t:?} is not a number");
        }
        Ok(v)
    }

    fn numbers<const N: usize>(&mut self) -> Result<[f64; N]> {
        self.expect("(")?;
        let mut out = [0.0; N];
        for v in &mut out {
            *v = self.number()?;
        }
        self.expect(")")?;
        Ok(out)
    }

    /// Everything up to the bracket that closes the one just read.
    fn skip_block(&mut self) -> Result<()> {
        let mut depth = 1;
        while depth > 0 {
            match self.next().context("the file is cut short")? {
                "{" => depth += 1,
                "}" => depth -= 1,
                _ => {}
            }
        }
        Ok(())
    }
}

pub(super) fn read(text: &str) -> Result<Raw> {
    let mut t = Tokens {
        rest: text,
        line: 1,
    };
    let mut raw = Raw::default();
    while let Some(word) = t.next() {
        if word != "{" {
            bail!("line {}: {word:?} is not in an entity", t.line);
        }
        entity(&mut t, &mut raw).with_context(|| format!("line {}", t.line))?;
    }
    if raw.entities.is_empty() {
        bail!("the file has no entities");
    }
    Ok(raw)
}

fn entity(t: &mut Tokens, raw: &mut Raw) -> Result<()> {
    let mut e = Entity::default();
    let mut model = Model::default();
    let mut middle = None;
    loop {
        match t.next().context("the file is cut short")? {
            "}" => break,
            "{" => {
                if let Some(o) = shape(t, &mut model)? {
                    middle = Some(o);
                }
            }
            key => {
                let value = t.next().context("the file is cut short")?;
                e.fields.insert(key.to_string(), value.to_string());
            }
        }
    }
    let world = raw.entities.is_empty();
    // Groups are only for the editor: their shapes are the world's.
    if !world && e.class() == "func_group" {
        if let Some(w) = raw.models.first_mut() {
            w.brushes.extend(model.brushes);
            w.patches.extend(model.patches);
        }
        return Ok(());
    }
    if world || !model.brushes.is_empty() || !model.patches.is_empty() {
        // In this file shapes are where they are, whatever "origin" says. A
        // brush of its own marks the middle of a part that turns or travels;
        // finished levels measure the others from there.
        if !world {
            e.fields.remove("origin");
            if let Some(o) = middle {
                e.fields
                    .insert("origin".into(), format!("{} {} {}", o.x, o.y, o.z));
                for (n, d) in model.brushes.iter_mut().flat_map(|b| &mut b.planes) {
                    *d -= n.dot(o);
                }
                for p in model.patches.iter_mut().flat_map(|p| &mut p.points) {
                    *p -= o;
                }
            }
        }
        e.model = Some(raw.models.len());
        raw.models.push(model);
    }
    raw.entities.push(e);
    Ok(())
}

/// Reads a brush or a patch. Gives the middle of one that only marks it.
fn shape(t: &mut Tokens, model: &mut Model) -> Result<Option<DVec3>> {
    match t.peek() {
        Some("patchDef2" | "patchDef3") => {
            let long = t.next() == Some("patchDef3");
            t.expect("{")?;
            let shader = t.next().context("the file is cut short")?;
            let size = if long {
                let v = t.numbers::<7>()?;
                [v[0], v[1]]
            } else {
                let v = t.numbers::<5>()?;
                [v[0], v[1]]
            };
            let [cols, rows] = size.map(|v| v as usize);
            if !(3..=255).contains(&cols) || !(3..=255).contains(&rows) {
                bail!("a patch of {cols} by {rows} points");
            }
            // The file has them column after column.
            let mut points = vec![DVec3::ZERO; cols * rows];
            t.expect("(")?;
            for c in 0..cols {
                t.expect("(")?;
                for r in 0..rows {
                    let [x, y, z, ..] = t.numbers::<5>()?;
                    points[r * cols + c] = DVec3::new(x, y, z);
                }
                t.expect(")")?;
            }
            t.expect(")")?;
            t.expect("}")?;
            t.expect("}")?;
            if cols % 2 == 1 && rows % 2 == 1 {
                let stuff = match stuff(&[shader]) {
                    Stuff::Is(Role::Solid) => Stuff::Is(Role::Solid),
                    Stuff::Is(_) => Stuff::Is(Role::Deco),
                    Stuff::Nothing => Stuff::Nothing,
                };
                model.patches.push(RawPatch {
                    width: cols,
                    points,
                    stuff,
                    look: None,
                });
            }
        }
        Some("brushDef") => {
            t.next();
            t.expect("{")?;
            let mut planes = Vec::new();
            let mut shaders = Vec::new();
            while t.peek() == Some("(") {
                planes.push(plane(t)?);
                t.expect("(")?;
                t.numbers::<3>()?;
                t.numbers::<3>()?;
                t.expect(")")?;
                shaders.push(t.next().context("the file is cut short")?);
                numbers_to_end(t);
            }
            t.expect("}")?;
            t.expect("}")?;
            return Ok(add_brush(model, planes, &shaders));
        }
        Some("(") => {
            let mut planes = Vec::new();
            let mut shaders = Vec::new();
            while t.peek() == Some("(") {
                planes.push(plane(t)?);
                shaders.push(t.next().context("the file is cut short")?);
                numbers_to_end(t);
            }
            t.expect("}")?;
            return Ok(add_brush(model, planes, &shaders));
        }
        // Something newer editors write.
        _ => t.skip_block()?,
    }
    Ok(None)
}

/// How the picture lies on a side, and its flags: not needed.
fn numbers_to_end(t: &mut Tokens) {
    while t.peek().is_some_and(|w| w != "(" && w != "}") {
        t.next();
    }
}

fn plane(t: &mut Tokens) -> Result<Plane> {
    let [a, b, c] = [t.numbers::<3>()?, t.numbers::<3>()?, t.numbers::<3>()?].map(DVec3::from);
    let n = (a - b).cross(c - b).normalize_or_zero();
    Ok((n, n.dot(a)))
}

fn add_brush(model: &mut Model, mut planes: Vec<Plane>, shaders: &[&str]) -> Option<DVec3> {
    // Three points in a line make no plane.
    planes.retain(|p| p.0 != DVec3::ZERO);
    if shaders
        .iter()
        .any(|s| s.to_ascii_lowercase().ends_with("common/origin"))
    {
        let c = corners(&planes);
        let min = c.iter().copied().reduce(DVec3::min)?;
        let max = c.iter().copied().reduce(DVec3::max)?;
        return Some((min + max) / 2.0);
    }
    model.brushes.push(RawBrush {
        planes,
        stuff: stuff(shaders),
        sides: Vec::new(),
        named: None,
    });
    None
}

/// What a brush is made of. The game looks it up by the names of its
/// pictures in files this does not have, so go by the names themselves.
fn stuff(shaders: &[&str]) -> Stuff {
    let names: Vec<String> = shaders
        .iter()
        .map(|s| s.to_ascii_lowercase().replace('\\', "/"))
        .collect();
    let any = |part: &str| names.iter().any(|n| n.contains(part));
    let common = |name: &str| {
        names
            .iter()
            .any(|n| n.trim_start_matches("textures/") == format!("common/{name}"))
    };
    if common("clip") || common("playerclip") || common("full_clip") {
        return Stuff::Is(Role::Blocker);
    }
    let helpers = [
        "trigger",
        "hint",
        "hintskip",
        "skip",
        "areaportal",
        "nodrop",
        "donotenter",
        "botclip",
        "weapclip",
        "missileclip",
        "nodraw",
        "nodrawnonsolid",
        "lightgrid",
        "cushion",
        "clusterportal",
    ];
    if helpers.iter().any(|h| common(h)) || any("skies/") || any("/sky") || any("fog") {
        return Stuff::Nothing;
    }
    if any("liquids/lava") || any("/lava") || any("slime") {
        return Stuff::Is(Role::Danger);
    }
    if any("liquids/") || any("/water") {
        return Stuff::Is(Role::Water);
    }
    Stuff::Is(Role::Solid)
}

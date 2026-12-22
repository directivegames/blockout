//! Turning levels of Quake III Arena into level files.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use blockout_core::{EXTENSION, Pictures, quake};

/// Reads `from` (a file, or a folder of `.pk3` files). `level` picks one
/// level by name. `out` is a file for one level, and a folder for several.
/// Gives a line about each, and whether all could be read.
pub fn import(
    from: &Path,
    level: Option<&str>,
    out: &Path,
    force: bool,
) -> Result<(Vec<String>, bool)> {
    let files = if from.is_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(from)
            .with_context(|| from.display().to_string())?
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| p.is_file() && quake::reads(p))
            .collect();
        files.sort();
        files
    } else {
        vec![from.to_path_buf()]
    };
    let mut found: Vec<(PathBuf, String)> = Vec::new();
    for f in files {
        let names = quake::levels_in(&f)?;
        for n in names {
            if level.is_some_and(|l| !l.eq_ignore_ascii_case(&n)) {
                continue;
            }
            // The game lets later files replace earlier ones.
            found.retain(|(_, have)| *have != n);
            found.push((f.clone(), n));
        }
    }
    found.sort_by(|a, b| a.1.cmp(&b.1));
    if found.is_empty() {
        match level {
            Some(l) => bail!("no level is named {l:?} in {}", from.display()),
            None => bail!("no levels in {}", from.display()),
        }
    }
    let one_file = out.to_string_lossy().ends_with(".json");
    if one_file && found.len() > 1 {
        bail!(
            "{} has {} levels: pick one with --map, or give a folder as --out. It has {}",
            from.display(),
            found.len(),
            found
                .iter()
                .map(|f| f.1.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    let mut lines = Vec::new();
    let mut whole = true;
    for (file, name) in found {
        let to = if one_file {
            out.to_path_buf()
        } else {
            out.join(format!("{name}.{EXTENSION}"))
        };
        if to.exists() && !force {
            bail!(
                "{} already exists (pass --force to replace it)",
                to.display()
            );
        }
        let got = match quake::import(&file, Some(&name)) {
            Ok(got) => got,
            // One that cannot be read does not stop the others.
            Err(e) if !one_file => {
                whole = false;
                lines.push(format!("{name}: not read: {e:#}"));
                continue;
            }
            Err(e) => return Err(e),
        };
        let pictures = Pictures {
            folder: None,
            kept: got.pictures,
        };
        pictures.save(&got.level, &to, force)?;
        got.level.save(&to)?;
        let mut line = format!(
            "Wrote {} ({}, {} pieces, {} materials).",
            to.display(),
            got.level.name,
            got.level.pieces.len(),
            got.level.materials.len()
        );
        for n in got.notes {
            line += " ";
            line += &n;
        }
        lines.push(line);
    }
    Ok((lines, whole))
}

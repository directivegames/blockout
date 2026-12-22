//! Checkpoints of a level file: copies to go back to, and the steps that
//! commands from outside the app took, to undo them. They lie in a folder
//! `.checkpoints` beside the level file, which git leaves out.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context as _, Result, bail};

use crate::level::Level;

/// How many steps are kept.
const MOST_STEPS: usize = 30;
const END: &str = ".blockout.json";
/// What the files of steps start with.
const STEP: &str = "~step-";

/// A copy with a name.
#[derive(Debug, Clone, PartialEq)]
pub struct Checkpoint {
    pub name: String,
    pub when: SystemTime,
}

fn folder(level: &Path) -> Result<PathBuf> {
    let name = level.file_name().context("not a level file")?;
    let name = name.to_string_lossy();
    let name = name.strip_suffix(END).unwrap_or(&name);
    Ok(level.with_file_name(".checkpoints").join(name))
}

/// Writes a file into the folder, which git leaves out.
fn write(level: &Path, file: &str, text: &str) -> Result<()> {
    let dir = folder(level)?;
    std::fs::create_dir_all(&dir).with_context(|| dir.display().to_string())?;
    let ignore = level.with_file_name(".checkpoints").join(".gitignore");
    if !ignore.exists() {
        std::fs::write(&ignore, "*\n").with_context(|| ignore.display().to_string())?;
    }
    let path = dir.join(file);
    std::fs::write(&path, text).with_context(|| path.display().to_string())
}

fn files(level: &Path) -> Result<Vec<(String, PathBuf)>> {
    let dir = folder(level)?;
    let Ok(all) = std::fs::read_dir(&dir) else {
        return Ok(Vec::new());
    };
    Ok(all
        .filter_map(|f| {
            let path = f.ok()?.path();
            let name = path.file_name()?.to_str()?.strip_suffix(END)?.to_string();
            Some((name, path))
        })
        .collect())
}

/// The checkpoints of a level, the newest first.
pub fn list(level: &Path) -> Result<Vec<Checkpoint>> {
    let mut all: Vec<Checkpoint> = files(level)?
        .into_iter()
        .filter(|(name, _)| !name.starts_with(STEP))
        .filter_map(|(name, path)| {
            let when = path.metadata().ok()?.modified().ok()?;
            Some(Checkpoint { name, when })
        })
        .collect();
    all.sort_by(|a, b| b.when.cmp(&a.when).then_with(|| a.name.cmp(&b.name)));
    Ok(all)
}

/// Keeps the level file as it is now under a name. Without one it gets a
/// number. Gives the name.
pub fn save(level: &Path, name: &str) -> Result<String> {
    let taken = list(level)?;
    let is_taken = |n: &str| taken.iter().any(|c| c.name.eq_ignore_ascii_case(n));
    let name = match name.trim() {
        "" => (1..)
            .map(|i| format!("checkpoint-{i}"))
            .find(|n| !is_taken(n))
            .unwrap_or_default(),
        n => n.to_string(),
    };
    let fits = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | ' ');
    if !name.chars().all(fits) || name.chars().count() > 60 {
        bail!("a checkpoint's name has letters, numbers, spaces, - and _, at most 60: {name:?}");
    }
    if is_taken(&name) {
        bail!("there is a checkpoint named {name:?} already: take another name");
    }
    let now = Level::load(level)?;
    write(level, &format!("{name}{END}"), &now.to_json())?;
    Ok(name)
}

/// The level as it was at a checkpoint.
pub fn load(level: &Path, name: &str) -> Result<Level> {
    let all = list(level)?;
    let Some(found) = all.iter().find(|c| c.name.eq_ignore_ascii_case(name)) else {
        let names: Vec<&str> = all.iter().map(|c| c.name.as_str()).collect();
        match names[..] {
            [] => bail!("no checkpoint is named {name:?}: the level has none"),
            _ => bail!(
                "no checkpoint is named {name:?}: the level has {}",
                names.join(", ")
            ),
        }
    };
    Level::load(&folder(level)?.join(format!("{}{END}", found.name)))
}

/// Puts the level file back to a checkpoint, as a step that [`undo`] can
/// take back. Gives the level before and after.
pub fn restore(level: &Path, name: &str) -> Result<(Level, Level)> {
    let then = load(level, name)?;
    let now = Level::load(level)?;
    save_step(level, &then)?;
    Ok((now, then))
}

/// The steps, the oldest first: number, a mark of the text it wrote, path.
fn steps(level: &Path) -> Result<Vec<(u64, String, PathBuf)>> {
    let mut all: Vec<_> = files(level)?
        .into_iter()
        .filter_map(|(name, path)| {
            let (number, mark) = name.strip_prefix(STEP)?.split_once('-')?;
            Some((number.parse().ok()?, mark.to_string(), path))
        })
        .collect();
    all.sort();
    Ok(all)
}

/// Tells one text from another (FNV-1a).
fn mark(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// Writes `new` to the level file, and keeps what was there for [`undo`].
pub fn save_step(level: &Path, new: &Level) -> Result<()> {
    let text = new.to_json();
    let Ok(before) = std::fs::read_to_string(level) else {
        return new.save(level);
    };
    let all = steps(level)?;
    let number = all.last().map_or(1, |s| s.0 + 1);
    let step = format!("{STEP}{number}-{}{END}", mark(&text));
    write(level, &step, &before)?;
    if let Err(e) = new.save(level) {
        // Nothing changed, so there is nothing to undo.
        let _ = std::fs::remove_file(folder(level)?.join(step));
        return Err(e);
    }
    let old = (all.len() + 1).saturating_sub(MOST_STEPS);
    for (_, _, path) in &all[..old] {
        // An old step more does no harm.
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

/// Takes the last step back. Gives the level before and after. Refuses when
/// something else, such as the app, changed the file since that step.
pub fn undo(level: &Path) -> Result<(Level, Level)> {
    let Some((_, wrote, path)) = steps(level)?.pop() else {
        bail!("there is no step to undo");
    };
    let text = std::fs::read_to_string(level).with_context(|| level.display().to_string())?;
    if mark(&text) != wrote {
        bail!(
            "the level was changed since the last step, by the app or another program, and undo \
             would lose that: undo it there, or restore a checkpoint"
        );
    }
    let now = Level::from_json(&text)?;
    let then = Level::load(&path)?;
    // As it was, letter by letter, so the step before it fits.
    let was = std::fs::read_to_string(&path)?;
    let tmp = level.with_extension("json.tmp");
    std::fs::write(&tmp, was).with_context(|| tmp.display().to_string())?;
    std::fs::rename(&tmp, level).with_context(|| level.display().to_string())?;
    std::fs::remove_file(&path).with_context(|| path.display().to_string())?;
    Ok((now, then))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::Preset;

    fn named(name: &str) -> Level {
        Level::new(name, Preset::Fps)
    }

    fn level_in(dir: &tempfile::TempDir) -> PathBuf {
        let path = dir.path().join("a.blockout.json");
        named("one").save(&path).unwrap();
        path
    }

    fn name(path: &Path) -> String {
        Level::load(path).unwrap().name
    }

    #[test]
    fn a_checkpoint_brings_a_level_back_and_that_can_be_undone() {
        let dir = tempfile::tempdir().unwrap();
        let path = level_in(&dir);
        assert_eq!(save(&path, "before bridge").unwrap(), "before bridge");
        assert_eq!(save(&path, "").unwrap(), "checkpoint-1");
        assert!(save(&path, "Before Bridge").is_err(), "it is not replaced");
        assert!(save(&path, "../x").is_err());
        save_step(&path, &named("two")).unwrap();
        let (now, then) = restore(&path, "before bridge").unwrap();
        assert_eq!((now.name.as_str(), then.name.as_str()), ("two", "one"));
        assert_eq!(name(&path), "one");
        undo(&path).unwrap();
        assert_eq!(name(&path), "two");
        let err = restore(&path, "nope").unwrap_err().to_string();
        assert!(err.contains("before bridge") && err.contains("checkpoint-1"));
        assert_eq!(list(&path).unwrap().len(), 2, "steps are not listed");
        let ignore = dir.path().join(".checkpoints/.gitignore");
        assert_eq!(std::fs::read_to_string(ignore).unwrap(), "*\n");
    }

    #[test]
    fn steps_are_undone_one_after_the_other_but_not_over_the_work_of_others() {
        let dir = tempfile::tempdir().unwrap();
        let path = level_in(&dir);
        for n in ["two", "three", "four"] {
            save_step(&path, &named(n)).unwrap();
        }
        undo(&path).unwrap();
        undo(&path).unwrap();
        assert_eq!(name(&path), "two");
        named("by hand").save(&path).unwrap();
        let err = undo(&path).unwrap_err().to_string();
        assert!(err.contains("changed since"), "{err}");
        assert_eq!(name(&path), "by hand");
        // A new step on top of that can be undone.
        save_step(&path, &named("five")).unwrap();
        undo(&path).unwrap();
        assert_eq!(name(&path), "by hand");
    }

    #[test]
    fn undo_after_a_change_that_changed_nothing_leaves_the_one_before() {
        let dir = tempfile::tempdir().unwrap();
        let path = level_in(&dir);
        save_step(&path, &named("two")).unwrap();
        save(&path, "same").unwrap();
        restore(&path, "same").unwrap();
        undo(&path).unwrap();
        assert_eq!(name(&path), "two");
    }

    #[test]
    fn a_save_that_fails_leaves_no_step() {
        let dir = tempfile::tempdir().unwrap();
        let path = level_in(&dir);
        save_step(&path, &named("two")).unwrap();
        // A folder where the new file is written first.
        let tmp = path.with_extension("json.tmp");
        std::fs::create_dir(&tmp).unwrap();
        assert!(save_step(&path, &named("three")).is_err());
        std::fs::remove_dir(&tmp).unwrap();
        undo(&path).unwrap();
        assert_eq!(name(&path), "one");
    }

    #[test]
    fn only_the_last_steps_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = level_in(&dir);
        for i in 0..MOST_STEPS + 5 {
            save_step(&path, &named(&format!("n{i}"))).unwrap();
        }
        assert_eq!(steps(&path).unwrap().len(), MOST_STEPS);
        undo(&path).unwrap();
        assert_eq!(name(&path), format!("n{}", MOST_STEPS + 3));
    }
}

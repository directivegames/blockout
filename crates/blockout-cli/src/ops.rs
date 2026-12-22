//! What the commands do, shared by the command line and the MCP server.

use std::collections::HashSet;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use blockout_core::check::{Problem, Route, Severity};
use blockout_core::checkpoint;
use blockout_core::command::{self, Command};
use blockout_core::floor::Floors;
use blockout_core::geom::piece_bounds;
use blockout_core::level::{Level, Piece, Preset};
use blockout_core::plan::{self, PlanOptions};
use blockout_core::{Pictures, Report, check, describe};
use glam::Vec3;
use serde_json::{Value, json};

/// Makes a new empty level file.
pub fn new_level(path: &Path, preset: Preset, name: &str, force: bool) -> Result<String> {
    if path.exists() && !force {
        bail!("{} already exists: use force to replace it", path.display());
    }
    let name = if name.is_empty() {
        path.file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.trim_end_matches(".json").trim_end_matches(".blockout"))
            .unwrap_or("Level")
            .to_string()
    } else {
        name.to_string()
    };
    checkpoint::save_step(path, &Level::new(&name, preset))?;
    Ok(format!(
        "Made {} ({} player sizes).",
        path.display(),
        preset.label()
    ))
}

/// Applies commands to a level file as one change, and says what changed
/// and which problems are new.
pub fn edit(path: &Path, commands: &[Command], dry_run: bool) -> Result<Value> {
    let mut level = Level::load(path)?;
    let before = check::check_each(&level);
    let applied = command::apply_all(&mut level, commands)?;
    let after = check::check_each(&level);
    if !dry_run {
        checkpoint::save_step(path, &level)?;
    }
    let messages = |r: &Report| -> HashSet<String> {
        let all = r.problems.iter().map(|p| p.message.clone());
        all.collect()
    };
    let (was, is) = (messages(&before), messages(&after));
    let new = after.problems.iter().filter(|p| !was.contains(&p.message));
    let mut new_problems: Vec<Problem> = new.cloned().collect();
    check::fold(&mut new_problems);
    let gone = before.problems.iter().filter(|p| !is.contains(&p.message));
    let fixed: Vec<&str> = gone.map(|p| p.message.as_str()).collect();
    Ok(json!({
        "saved": !dry_run,
        "created": applied.created,
        "changed": applied.changed,
        "deleted": applied.deleted,
        "errors": after.errors(),
        "warnings": after.warnings(),
        "new_problems": new_problems,
        "fixed_problems": fixed,
    }))
}

/// The level in `path` with `trying` done to it, for a look at what it would
/// be like: the file stays as it is. Without a file, a level made only of
/// `trying`.
pub fn open(path: Option<&Path>, trying: &[Command]) -> Result<Level> {
    let mut level = match path {
        Some(p) => Level::load(p)?,
        None => Level::new("Try", Preset::Fps),
    };
    command::apply_all(&mut level, trying).context("the commands to try")?;
    Ok(level)
}

/// Keeps a level to go back to, lists what was kept, goes back, or takes the
/// last change back.
pub fn checkpoint(path: &Path, action: &str, name: &str) -> Result<String> {
    let back = |to: &str, (now, then): (Level, Level)| {
        let d = plan::diff(&now, &then);
        format!(
            "{to} It has {} pieces: {} came back, {} went away, {} changed. undo takes this \
             back.",
            then.pieces.len(),
            d.added.len(),
            d.removed.len(),
            d.changed.len()
        )
    };
    match action {
        "save" => {
            let name = checkpoint::save(path, name)?;
            Ok(format!(
                "Kept as {name:?}. restore {name:?} goes back to it."
            ))
        }
        "list" => {
            let all = checkpoint::list(path)?;
            if all.is_empty() {
                return Ok("The level has no checkpoints. save makes one.".into());
            }
            let line = |c: &checkpoint::Checkpoint| {
                let pieces = checkpoint::load(path, &c.name).map_or(0, |l| l.pieces.len());
                let ago = c.when.elapsed().map_or(0, |d| d.as_secs()) / 60;
                let ago = match ago {
                    0 => "just now".to_string(),
                    m if m < 120 => format!("{m} minutes ago"),
                    m if m < 60 * 48 => format!("{} hours ago", m / 60),
                    m => format!("{} days ago", m / (60 * 24)),
                };
                format!("- {}: {pieces} pieces, {ago}", c.name)
            };
            Ok(all.iter().map(line).collect::<Vec<_>>().join("\n"))
        }
        "restore" if name.trim().is_empty() => {
            bail!("restore wants the name of a checkpoint: list shows them")
        }
        "restore" => {
            let both = checkpoint::restore(path, name)?;
            Ok(back(&format!("The level is as it was at {name:?}."), both))
        }
        "undo" => {
            let both = checkpoint::undo(path)?;
            let text = back("The last change is undone.", both);
            Ok(text.replace(" undo takes this back.", ""))
        }
        _ => bail!("unknown action {action:?}: use save, list, restore or undo"),
    }
}

/// The pieces named and those near a piece or a point, with their fields.
pub fn pieces(level: &Level, names: &[&str], near: Option<&str>, radius: f32) -> Result<String> {
    if let Some(n) = names.iter().find(|n| level.find(n).is_none()) {
        bail!("no piece is named {n:?}");
    }
    let near = near.map(|n| -> Result<_> {
        let piece = level.find(n).map(|i| &level.pieces[i]);
        if let Some(b) = piece.and_then(|p| piece_bounds(level, p)) {
            return Ok((b.center(), radius));
        }
        let parts: Vec<f32> = n.split(',').filter_map(|v| v.trim().parse().ok()).collect();
        match parts[..] {
            [x, y, z] => Ok((Vec3::new(x, y, z), radius)),
            _ => bail!("near is {n:?}, which is no piece and no point \"x,y,z\""),
        }
    });
    const MOST: usize = 60;
    let mut lines = describe::pieces(level, names, near.transpose()?);
    if lines.is_empty() {
        return Ok("There is nothing there. Take a larger radius.".into());
    }
    if lines.len() > MOST {
        let more = format!("... and {} more: take a smaller radius", lines.len() - MOST);
        lines.truncate(MOST);
        lines.push(more);
    }
    Ok(lines.join("\n"))
}

pub fn describe_level(level: &Level) -> String {
    describe::describe(level, Some(&check(level)))
}

/// The check results as plain text, problems numbered as in the plan image.
pub fn report_text(report: &Report) -> String {
    let mut s = format!(
        "{} errors, {} warnings. The player can reach {:.0}% of the places to stand.\n",
        report.errors(),
        report.warnings(),
        report.stats.reachable * 100.0
    );
    if let Some(r) = &report.route {
        s += &format!("Route from start to goal: {}\n", way(r));
    }
    if let Some(r) = &report.other_route {
        s += &format!("Another way there: {}\n", way(r));
    }
    if !report.unreached.is_empty() {
        let places: Vec<String> = report
            .unreached
            .iter()
            .map(|u| {
                let [x, y, z] = u.at;
                let (name, area) = (&u.piece, u.area.max(1.0));
                format!("{name} at ({x:.1}, {y:.1}, {z:.1}), {area:.0} m²")
            })
            .collect();
        s += &format!("Largest places not reached: {}.\n", places.join("; "));
    }
    for (i, p) in report.problems.iter().enumerate() {
        s += &format!("{}. {}\n", i + 1, problem_text(p));
    }
    s
}

pub fn problem_text(p: &Problem) -> String {
    let sev = match p.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Info => "info",
    };
    let at =
        p.at.map(|a| format!(" (at {:.1}, {:.1}, {:.1})", a[0], a[1], a[2]))
            .unwrap_or_default();
    format!("{sev} [{}]: {}{at}", p.check, p.message)
}

/// How many jumps of a route are listed.
const MOST_JUMPS: usize = 8;

fn way(r: &Route) -> String {
    let mut s = format!(
        "{:.1} m, about {:.1} s, {} jumps",
        r.length, r.seconds, r.jumps
    );
    if !r.jumps_from.is_empty() {
        let places = r.jumps_from.iter().take(MOST_JUMPS);
        let places: Vec<String> = places
            .map(|[x, y, z]| format!("({x:.1}, {y:.1}, {z:.1})"))
            .collect();
        let more = match r.jumps_from.len() > MOST_JUMPS {
            true => " and more",
            false => "",
        };
        s += &format!(" from {}{more}", places.join(", "));
    }
    if r.rides > 0 {
        let rides = if r.rides == 1 { "ride" } else { "rides" };
        s += &format!(", {} {rides} (lift, pad or teleporter)", r.rides);
    }
    if r.through.len() > 1 {
        s += &format!(", through {}", r.through.join(", "));
    }
    s + "."
}

/// What to draw for `render`.
#[derive(Debug, Clone)]
pub struct RenderArgs {
    /// plan, plan:<floor>, top, iso, eye:<marker>, camera:<marker>,
    /// room:<name>, at:<place>
    pub view: String,
    pub width: u32,
    pub height: u32,
    pub cut: Option<f32>,
    /// Only this floor, by name (plan view).
    pub floor: Option<String>,
    pub labels: bool,
    pub checks: bool,
    /// Draw blockers, the walls the player does not see.
    pub blockers: bool,
    /// Where the pictures of the level's materials are, to draw them.
    pub pictures: Option<Pictures>,
    /// As play mode shows it, with the light of lamps (3D views).
    pub light: bool,
    pub highlight: Vec<String>,
}

impl Default for RenderArgs {
    fn default() -> Self {
        Self {
            view: "plan".into(),
            width: 0,
            height: 0,
            cut: None,
            floor: None,
            labels: true,
            checks: true,
            blockers: true,
            pictures: None,
            light: false,
            highlight: Vec::new(),
        }
    }
}

/// Draws a level as PNG bytes.
pub fn render(level: &Level, args: &RenderArgs) -> Result<Vec<u8>> {
    let mut all = render_views(level, std::slice::from_ref(&args.view), args)?;
    Ok(all.remove(0))
}

/// Draws a level once for each of `views`, as PNG bytes.
pub fn render_views(level: &Level, views: &[String], args: &RenderArgs) -> Result<Vec<Vec<u8>>> {
    let is_plan = |v: &str| v == "plan" || v.starts_with("plan:");
    let all = views.iter().map(String::as_str);
    let in_3d: Vec<&str> = all.filter(|v| !is_plan(v)).collect();
    // As play mode shows it, there are no checks to see.
    let in_plan = in_3d.len() < views.len();
    let report = (args.checks && (in_plan || !args.light)).then(|| check(level));
    if args.light && in_3d.is_empty() {
        bail!("the plan has no light: use another view, such as room:<name>, eye or iso");
    }
    let mut drawn = if in_3d.is_empty() {
        Vec::new()
    } else {
        crate::views::render(level, &in_3d, report.as_ref(), args)?
    }
    .into_iter();
    views
        .iter()
        .map(|v| {
            if !is_plan(v) {
                return drawn.next().context("a picture is missing");
            }
            let floor = v.strip_prefix("plan:").or(args.floor.as_deref());
            plan::plan_png(
                level,
                &PlanOptions {
                    width: args.width,
                    height: args.height,
                    cut: args.cut,
                    floor,
                    labels: args.labels,
                    blockers: args.blockers,
                    report: report.as_ref(),
                    highlight: &args.highlight,
                    trails: &[],
                },
            )
        })
        .collect()
}

/// The views that "floors" and "rooms" stand for: the plan of each floor,
/// and each room with walls from its corner.
pub fn views_of(level: &Level, what: &str) -> Option<Vec<String>> {
    match what {
        "floors" => {
            let floors = Floors::of(level);
            let all = floors.list().iter().rev();
            Some(all.map(|f| format!("plan:{}", f.name)).collect())
        }
        "rooms" => {
            let rooms = level.pieces.iter().filter_map(|p| match p {
                Piece::Room(r) if r.walls => Some(format!("room:{}", r.name)),
                _ => None,
            });
            Some(rooms.collect())
        }
        _ => None,
    }
}

pub fn diff(old: &Level, new: &Level, args: &RenderArgs) -> Result<Vec<u8>> {
    plan::diff_png(
        old,
        new,
        &PlanOptions {
            width: args.width,
            height: args.height,
            cut: args.cut,
            floor: args.floor.as_deref(),
            labels: args.labels,
            blockers: args.blockers,
            report: None,
            highlight: &[],
            trails: &[],
        },
    )
}

pub fn export(path: &Path, out: &Path) -> Result<String> {
    let level = Level::load(path)?;
    let glb = blockout_core::gltf::export_glb(&level)?;
    std::fs::write(out, &glb).with_context(|| format!("{}", out.display()))?;
    Ok(format!(
        "Wrote {} ({} KB, {} pieces).",
        out.display(),
        glb.len().div_ceil(1024),
        level.pieces.len()
    ))
}

/// The format of the pieces, groups and commands in `names`, with commas
/// between them, or of everything.
pub fn format_help(names: &str) -> Result<String> {
    let names = names.split(',').map(str::trim).filter(|n| !n.is_empty());
    blockout_core::format::format_help(&names.collect::<Vec<_>>())
}

pub fn schema() -> String {
    serde_json::to_string_pretty(&blockout_core::schema()).expect("schema serializes")
}

/// Reads commands given as JSON text: one command or a list.
pub fn parse_commands(text: &str) -> Result<Vec<Command>> {
    command::parse(text)
}

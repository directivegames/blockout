//! What the commands do, shared by the command line and the MCP server.

use std::path::Path;

use anyhow::{Context as _, Result, bail};
use blockout_core::check::Severity;
use blockout_core::command::{self, Command};
use blockout_core::level::{Level, Preset};
use blockout_core::plan::{self, PlanOptions};
use blockout_core::{Pictures, Report, check, describe};
use serde_json::{Value, json};

/// Makes a new empty level file.
pub fn new_level(path: &Path, preset: Preset, name: &str, force: bool) -> Result<String> {
    if path.exists() && !force {
        bail!(
            "{} already exists (pass --force to replace it)",
            path.display()
        );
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
    let level = Level::new(&name, preset);
    level.save(path)?;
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
    let before = check(&level);
    let applied = command::apply_all(&mut level, commands)?;
    let after = check(&level);
    if !dry_run {
        level.save(path)?;
    }
    let new_problems: Vec<_> = after
        .problems
        .iter()
        .filter(|p| !before.problems.iter().any(|b| b.message == p.message))
        .collect();
    let fixed: Vec<_> = before
        .problems
        .iter()
        .filter(|p| !after.problems.iter().any(|a| a.message == p.message))
        .map(|p| p.message.clone())
        .collect();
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

pub fn describe_file(path: &Path) -> Result<String> {
    let level = Level::load(path)?;
    let report = check(&level);
    Ok(describe(&level, Some(&report)))
}

pub fn check_file(path: &Path) -> Result<(Level, Report)> {
    let level = Level::load(path)?;
    let report = check(&level);
    Ok((level, report))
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
        s += &format!(
            "Route from start to goal: {:.1} m, about {:.1} s, {} jumps.\n",
            r.length, r.seconds, r.jumps
        );
    }
    for (i, p) in report.problems.iter().enumerate() {
        let sev = match p.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        };
        let at =
            p.at.map(|a| format!(" (at {:.1}, {:.1}, {:.1})", a[0], a[1], a[2]))
                .unwrap_or_default();
        s += &format!("{}. {sev} [{}]: {}{at}\n", i + 1, p.check, p.message);
    }
    s
}

/// What to draw for `render`.
#[derive(Debug, Clone)]
pub struct RenderArgs {
    /// plan, top, iso, eye:<marker>, camera:<marker>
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
            highlight: Vec::new(),
        }
    }
}

/// Draws a level as PNG bytes.
pub fn render(level: &Level, args: &RenderArgs) -> Result<Vec<u8>> {
    let report = args.checks.then(|| check(level));
    if args.view == "plan" {
        return plan::plan_png(
            level,
            &PlanOptions {
                width: args.width,
                height: args.height,
                cut: args.cut,
                floor: args.floor.as_deref(),
                labels: args.labels,
                blockers: args.blockers,
                report: report.as_ref(),
                highlight: &args.highlight,
                trails: &[],
            },
        );
    }
    crate::views::render(level, report.as_ref(), args)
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

pub fn schema() -> String {
    serde_json::to_string_pretty(&blockout_core::schema()).expect("schema serializes")
}

/// Reads commands given as JSON text: one command or a list.
pub fn parse_commands(text: &str) -> Result<Vec<Command>> {
    command::parse(text)
}

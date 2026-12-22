//! The MCP server: Blockout's commands as tools an AI agent can call
//! (Claude Code, Codex, Cursor and others). JSON-RPC 2.0, one message per
//! line on stdin and stdout. Images come back as image content, so the
//! agent can look at them.
//!
//! Set it up in an agent as a stdio server running `blockout-cli mcp`.
//! Relative file paths are taken from the folder the server runs in.

use std::collections::HashMap;
use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use blockout_core::command::{self, Command};
use blockout_core::level::{Level, Preset};
use blockout_core::{Pictures, check};
use serde_json::{Value, json};

use crate::ops;

/// Runs until stdin closes.
pub fn serve() -> Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    let mut server = Server::default();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => server.handle(&msg),
            Err(e) => Some(json!({
                "jsonrpc": "2.0", "id": null,
                "error": { "code": -32700, "message": format!("not JSON: {e}") },
            })),
        };
        if let Some(reply) = reply {
            writeln!(stdout, "{}", serde_json::to_string(&reply)?)?;
            stdout.flush()?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Server {
    /// Each file as it was when this session first touched it, for `diff`.
    first_seen: HashMap<PathBuf, Level>,
}

impl Server {
    fn handle(&mut self, msg: &Value) -> Option<Value> {
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        // Notifications get no reply.
        let id = id?;
        let result = match method {
            "initialize" => {
                let version = msg["params"]["protocolVersion"]
                    .as_str()
                    .unwrap_or("2025-06-18")
                    .to_string();
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "blockout", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": INSTRUCTIONS,
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": tools() })),
            "tools/call" => {
                let name = msg["params"]["name"].as_str().unwrap_or("");
                let args = msg["params"]["arguments"].clone();
                Ok(match self.call(name, &args) {
                    Ok(content) => json!({ "content": content, "isError": false }),
                    Err(e) => json!({
                        "content": [{ "type": "text", "text": format!("{e:#}") }],
                        "isError": true,
                    }),
                })
            }
            _ => Err(json!({ "code": -32601, "message": format!("unknown method {method:?}") })),
        };
        Some(match result {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Err(e) => json!({ "jsonrpc": "2.0", "id": id, "error": e }),
        })
    }

    fn remember(&mut self, path: &Path) {
        if !self.first_seen.contains_key(path)
            && let Ok(level) = Level::load(path)
        {
            self.first_seen.insert(path.to_path_buf(), level);
        }
    }

    /// The level the arguments mean: the file, with the commands in `try`
    /// done to it, or a level made only of those.
    fn level(&mut self, args: &Value) -> Result<Level> {
        let file = args["file"].as_str().map(Path::new);
        let trying = commands_or_file(args, "try", "try_file")?.unwrap_or_default();
        match file {
            Some(f) => self.remember(f),
            None if trying.is_empty() => {
                bail!("missing \"file\" (or give only \"try\", for a level made of those commands)")
            }
            None => {}
        }
        ops::open(file, &trying)
    }

    fn call(&mut self, name: &str, args: &Value) -> Result<Vec<Value>> {
        let file = || -> Result<PathBuf> {
            args["file"]
                .as_str()
                .map(PathBuf::from)
                .context("missing \"file\"")
        };
        let text = |s: String| vec![json!({ "type": "text", "text": s })];
        match name {
            "blockout_new" => {
                let preset = match args["preset"].as_str() {
                    Some(p) => Preset::parse(p).with_context(|| format!("unknown preset {p:?}"))?,
                    None => Preset::Fps,
                };
                let f = file()?;
                let msg = ops::new_level(
                    &f,
                    preset,
                    args["name"].as_str().unwrap_or(""),
                    args["force"].as_bool().unwrap_or(false),
                )?;
                self.remember(&f);
                Ok(text(msg))
            }
            "blockout_edit" => {
                let f = file()?;
                self.remember(&f);
                let commands = commands_or_file(args, "commands", "commands_file")?;
                let commands = commands.context(
                    "missing \"commands\" (a list of edit commands) or \"commands_file\"",
                )?;
                let dry_run = args["dry_run"].as_bool().unwrap_or(false);
                let mut out = ops::edit(&f, &commands, dry_run)?;
                // One line each, as blockout_check says them.
                if let Some(new) = out["new_problems"].as_array_mut() {
                    for p in new {
                        if let Ok(one) = serde_json::from_value(p.clone()) {
                            *p = json!(ops::problem_text(&one));
                        }
                    }
                }
                out["created"] = new_names(&out["created"], &commands);
                if commands.iter().any(|c| matches!(c, Command::Clear)) {
                    let all = out["deleted"].as_array().map_or(0, Vec::len);
                    out["deleted"] = json!([format!("everything: {all} pieces")]);
                }
                for k in ["changed", "deleted", "new_problems", "fixed_problems"] {
                    shorten(&mut out[k]);
                }
                let mut out = text(out.to_string());
                if let Some(to) = args["play"].as_str() {
                    let mut level = Level::load(&f)?;
                    if dry_run {
                        command::apply_all(&mut level, &commands)?;
                    }
                    let runs = crate::play::play_to(&level, to, None, true, false);
                    match runs {
                        Ok(runs) => {
                            out.extend(text(format!("play: {}", runs.text)));
                            out.extend(ends(&level, &runs.trails)?);
                        }
                        // The change was made all the same.
                        Err(e) => out.extend(text(format!("play: {e:#}"))),
                    }
                }
                Ok(out)
            }
            "blockout_checkpoint" => {
                let f = file()?;
                self.remember(&f);
                let action = args["action"].as_str().unwrap_or("list");
                let name = args["name"].as_str().unwrap_or("");
                Ok(text(ops::checkpoint(&f, action, name)?))
            }
            "blockout_describe" => {
                let level = self.level(args)?;
                let names = args["names"].as_array().into_iter().flatten();
                let names: Vec<&str> = names.filter_map(Value::as_str).collect();
                let near = place(&args["near"]);
                if names.is_empty() && near.is_none() {
                    return Ok(text(ops::describe_level(&level)));
                }
                let radius = args["radius"].as_f64().unwrap_or(3.0) as f32;
                Ok(text(ops::pieces(&level, &names, near.as_deref(), radius)?))
            }
            "blockout_check" => {
                let level = self.level(args)?;
                Ok(text(ops::report_text(&check(&level))))
            }
            "blockout_render" => {
                let level = self.level(args)?;
                let mut r = ops::RenderArgs::default();
                if let Some(v) = args["view"].as_str() {
                    r.view = v.to_string();
                }
                // One picture, or several smaller ones.
                let mut views = Vec::new();
                let asked = match &args["views"] {
                    Value::Array(all) => all.iter().filter_map(Value::as_str).collect(),
                    Value::String(one) => vec![one.as_str()],
                    _ => vec![r.view.as_str()],
                };
                for v in asked {
                    match ops::views_of(&level, v) {
                        Some(all) => views.extend(all),
                        None => views.push(v.to_string()),
                    }
                }
                if views.is_empty() {
                    bail!("there is nothing to draw: views is empty, or the level has no rooms");
                }
                let left_out = views.split_off(views.len().min(MOST_VIEWS));
                let several = views.len() > 1;
                r.width = args["width"].as_u64().unwrap_or(0) as u32;
                r.height = args["height"].as_u64().unwrap_or(0) as u32;
                if r.width == 0 && (several || !views[0].starts_with("plan")) {
                    (r.width, r.height) = if several { (800, 560) } else { (1280, 800) };
                }
                r.cut = args["cut"].as_f64().map(|c| c as f32);
                r.floor = args["floor"].as_str().map(String::from);
                r.light = args["light"].as_bool().unwrap_or(false);
                r.labels = args["labels"].as_bool().unwrap_or(true);
                r.checks = args["checks"].as_bool().unwrap_or(true);
                r.blockers = args["blockers"].as_bool().unwrap_or(true);
                let materials = args["materials"].as_bool().unwrap_or(true);
                r.pictures = materials.then(|| pictures_of(args));
                if let Some(h) = args["highlight"].as_array() {
                    r.highlight = h
                        .iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect();
                }
                let mut out = Vec::new();
                let pngs = ops::render_views(&level, &views, &r)?;
                for (i, (v, png)) in views.iter().zip(pngs).enumerate() {
                    if several {
                        out.push(json!({ "type": "text", "text": format!("{v}:") }));
                    }
                    out.push(match v.starts_with("plan") {
                        true => image(&png),
                        false => json!({
                            "type": "image",
                            "data": base64::engine::general_purpose::STANDARD
                                .encode(crate::views::jpeg_of(&png)?),
                            "mimeType": "image/jpeg",
                        }),
                    });
                    if let Some(p) = args["out"].as_str() {
                        let p = if several {
                            beside_name(p, i + 1, v)
                        } else {
                            p.into()
                        };
                        std::fs::write(&p, &png).with_context(|| p.display().to_string())?;
                        let saved = format!("Also saved to {}.", p.display());
                        out.push(json!({ "type": "text", "text": saved }));
                    }
                }
                if !left_out.is_empty() {
                    let more =
                        format!("Not drawn, ask for them in views: {}.", left_out.join(", "));
                    out.push(json!({ "type": "text", "text": more }));
                }
                Ok(out)
            }
            "blockout_diff" => {
                let f = file()?;
                let new = Level::load(&f)?;
                let old = match (args["old"].as_str(), args["checkpoint"].as_str()) {
                    (_, Some(c)) => blockout_core::checkpoint::load(&f, c)?,
                    (Some(p), None) => Level::load(Path::new(p))?,
                    (None, None) => self
                        .first_seen
                        .get(&f)
                        .cloned()
                        .context("no earlier version: pass \"old\", or touch the file with another tool first")?,
                };
                let png = ops::diff(&old, &new, &ops::RenderArgs::default())?;
                let d = blockout_core::plan::diff(&old, &new);
                Ok(vec![
                    image(&png),
                    json!({ "type": "text", "text": format!(
                        "Added: {:?}\nRemoved: {:?}\nChanged: {:?}", d.added, d.removed, d.changed
                    )}),
                ])
            }
            "blockout_import" => {
                let path = |k: &str| {
                    let v = args[k].as_str().map(PathBuf::from);
                    v.with_context(|| format!("missing {k:?}"))
                };
                let (lines, _) = crate::import::import(
                    &path("from")?,
                    args["level"].as_str(),
                    &path("out")?,
                    args["force"].as_bool().unwrap_or(false),
                )?;
                Ok(text(lines.join("\n")))
            }
            "blockout_play" => {
                let level = self.level(args)?;
                let run = !args["walk"].as_bool().unwrap_or(false);
                let show = args["trail"].as_bool().unwrap_or(false);
                let from = place(&args["from"]);
                let from = from.as_deref();
                if let Some(to) = args["to"].as_str() {
                    let runs = crate::play::play_to(&level, to, from, run, show)?;
                    let mut out = text(runs.text.to_string());
                    out.extend(ends(&level, &runs.trails)?);
                    return Ok(out);
                }
                let route = match &args["route"] {
                    Value::Null => None,
                    v => Some(
                        serde_json::from_value::<Vec<[f32; 3]>>(v.clone())
                            .context("\"route\" should be a list of [x, y, z] points")?,
                    ),
                };
                let run = crate::play::play(&level, route, from, run)?;
                let mut told = crate::play::summary(&run);
                if run.fine() && !show {
                    told.as_object_mut().map(|t| t.remove("trail"));
                }
                let mut out = text(told.to_string());
                let trail = std::slice::from_ref(&run.result.trail);
                if show {
                    out.push(image(&crate::play::trail_png(&level, trail, None)?));
                } else if !run.fine() {
                    out.extend(ends(&level, trail)?);
                }
                Ok(out)
            }
            "blockout_export" => {
                let out = args["out"].as_str().context("missing \"out\"")?;
                Ok(text(ops::export(&file()?, Path::new(out))?))
            }
            "blockout_schema" => {
                if args["json"].as_bool().unwrap_or(false) {
                    return Ok(text(ops::schema()));
                }
                let names = args["names"].as_str().unwrap_or("");
                Ok(text(ops::format_help(names)?))
            }
            other => bail!("unknown tool {other:?}"),
        }
    }
}

/// The most pictures in one answer.
const MOST_VIEWS: usize = 12;
/// Longer lists of names or problems are cut to this many.
const MOST_NAMES: usize = 20;

/// Edit commands as an agent sends them: a list, one alone, or as text.
fn commands_in(v: &Value) -> Result<Vec<Command>> {
    match v {
        Value::String(s) => ops::parse_commands(s),
        Value::Array(_) | Value::Object(_) => ops::parse_commands(&v.to_string()),
        _ => bail!("the commands should be a list"),
    }
}

/// Pictures of where runs ended, each with the name of its floor.
fn ends(level: &Level, trails: &[Vec<[f32; 3]>]) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for (floor, png) in crate::play::ends_png(level, trails)? {
        out.push(json!({ "type": "text", "text": format!("plan:{floor}:") }));
        out.push(image(&png));
    }
    Ok(out)
}

/// The names of new pieces that the commands did not give: the parts of
/// each group in one line, and the pieces that got a name by themselves.
fn new_names(created: &Value, commands: &[Command]) -> Value {
    let names = created.as_array().into_iter().flatten();
    let mut names: Vec<&str> = names.filter_map(Value::as_str).collect();
    let count = names.len();
    names.retain(|n| {
        !commands.iter().any(|c| match c {
            Command::Add { piece, .. } => piece.name() == *n,
            _ => false,
        })
    });
    let mut out: Vec<String> = Vec::new();
    for group in commands.iter().filter_map(|c| match c {
        Command::Build { group, .. } if !group.name().is_empty() => Some(group.name()),
        _ => None,
    }) {
        let is_part = |n: &&str| n.strip_prefix(group).is_some_and(|r| r.starts_with('_'));
        let parts: Vec<&str> = names.iter().copied().filter(is_part).collect();
        let itself = names.contains(&group);
        names.retain(|n| *n != group && !is_part(n));
        let ends: Vec<&str> = parts.iter().map(|n| &n[group.len()..]).collect();
        let ends = runs_of(&ends).join(", ");
        out.push(match (itself, parts.is_empty()) {
            (true, false) => format!("{group} and {group}{ends}"),
            (false, false) => format!("{group}{ends}"),
            _ => group.to_string(),
        });
    }
    out.extend(runs_of(&names));
    let mut out = json!(out);
    shorten(&mut out);
    json!({ "pieces": count, "not_named_by_you": out })
}

/// Names that only count up, such as bar_1, bar_2, bar_3, as "bar_1 to 3".
fn runs_of(names: &[&str]) -> Vec<String> {
    let split = |n: &str| -> Option<(String, u32)> {
        let (stem, number) = n.rsplit_once('_')?;
        Some((stem.to_string(), number.parse().ok()?))
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < names.len() {
        let mut last = i;
        if let Some((stem, first)) = split(names[i]) {
            let follows = |k: usize| {
                let next = names.get(k).and_then(|n| split(n));
                next == Some((stem.clone(), first + (k - i) as u32))
            };
            while follows(last + 1) {
                last += 1;
            }
        }
        out.push(match (last > i, names[last].rsplit_once('_')) {
            (true, Some((_, number))) => format!("{} to {number}", names[i]),
            _ => names[i].to_string(),
        });
        i = last + 1;
    }
    out
}

/// The commands in `key`, or in the file that `file_key` names.
fn commands_or_file(args: &Value, key: &str, file_key: &str) -> Result<Option<Vec<Command>>> {
    match (&args[key], args[file_key].as_str()) {
        (Value::Null, None) => Ok(None),
        (Value::Null, Some(p)) => {
            let text = std::fs::read_to_string(p).with_context(|| p.to_string())?;
            ops::parse_commands(&text)
                .with_context(|| p.to_string())
                .map(Some)
        }
        (_, Some(_)) => bail!("give {key:?} or {file_key:?}, not both"),
        (v, None) => commands_in(v).map(Some),
    }
}

/// A name, or a point as a list or as text.
fn place(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        v => Some(v.to_string().replace(['[', ']'], "")),
    }
}

/// Cuts a long list of names.
fn shorten(names: &mut Value) {
    if let Some(all) = names.as_array_mut()
        && all.len() > MOST_NAMES
    {
        let more = all.len() - MOST_NAMES;
        all.truncate(MOST_NAMES);
        all.push(json!(format!("... and {more} more")));
    }
}

/// Where the pictures of the materials of the level in `file` are.
fn pictures_of(args: &Value) -> Pictures {
    Pictures::beside(Path::new(args["file"].as_str().unwrap_or("")))
}

/// `out.png` with a number and the view in its name.
fn beside_name(out: &str, number: usize, view: &str) -> PathBuf {
    let out = Path::new(out);
    let safe = |c: char| {
        if c.is_alphanumeric() || c == '_' {
            c
        } else {
            '-'
        }
    };
    let view: String = view.chars().map(safe).collect();
    let stem = out.file_stem().unwrap_or_default().to_string_lossy();
    out.with_file_name(format!("{stem}-{number}-{view}.png"))
}

fn image(png: &[u8]) -> Value {
    json!({
        "type": "image",
        "data": base64::engine::general_purpose::STANDARD.encode(png),
        "mimeType": "image/png",
    })
}

const INSTRUCTIONS: &str = "Blockout builds game levels from simple shapes. A level is a \
.blockout.json file: player sizes and a list of pieces (room, block, ramp, stairs, pillar, \
opening, cut, brush, curve, lift, jump_pad, teleporter, marker, lamp, note). Axes: x east, y up, \
z south, metres; pieces are placed by the centre of their footprint (x, z) and the height of their \
bottom (y). w is always the size east-west and d north-south, also of stairs and ramps that climb \
east. Rooms get a floor and four walls, and a ceiling if asked; rooms that touch share a wall; an \
opening (door or window) on a room's side cuts it.

Place things without working out coordinates: add and build take in: <room>, and then count x, y and \
z from the middle of that room's floor. The group adjoin builds a room beside another one, with a door \
between them. The group stairway adds stairs, the hole over them and rails in one go. There are also \
the groups railing, torch (on a wall of a room) and portals (two teleporters).

Storeys: a room's y is the top of its floor. Floors and ceilings are 0.2 m thick, below y and above \
y + h, so under a storey H higher, a room with a ceiling needs h = H - 0.4. The floors of a level \
follow from the heights of its rooms, and the lowest is named Ground. Once you name or add one with \
set_floor or add_floor, the level keeps a list, and each further floor needs an add_floor.

Light: a level without lamps has daylight everywhere. With the first lamp, closed rooms that no \
lamp is near are dark in play mode; blockout_check says which, and blockout_render with light true \
shows it.

Workflow: blockout_new, then one large blockout_edit with everything and play: all (hundreds of \
commands are fine; one that fails changes nothing, and says every command that is wrong). It answers \
with the problems the checks find and with which markers a player reaches with real movement. Fix \
those, then look at it: blockout_render with views [\"floors\"], and [\"rooms\"] with light true. A level \
needs a start marker, and usually a goal marker. To build a level anew, send clear and all the adds \
in one blockout_edit. blockout_schema tells the fields of a piece, group or command, and \
blockout_describe with names or near those of the pieces of the level. The Blockout app reloads the \
file when it changes, so a person watching sees each edit.

Save effort: check, describe, render and play take try (or try_file), commands done to a copy, so no \
throwaway files are needed; without a file you get a small level to test one thing. \
blockout_checkpoint keeps a level under a name before a large change, goes back to it, and undoes the \
last edits. A list of commands that a script wrote goes in as commands_file. If the checks and play \
disagree, play names the piece that was in the way: work around it, and tell the person about it. Do \
not search for the cause by removing pieces one by one.";

fn file_prop() -> Value {
    json!({ "type": "string", "description": "Path of the .blockout.json level file." })
}

fn try_prop() -> Value {
    json!({ "type": "array", "items": { "type": "object" }, "description": "Edit commands to do to a copy first, to see what they would do. The file stays as it is. Without file: a level made only of these, with fps player sizes." })
}

fn try_file_prop() -> Value {
    json!({ "type": "string", "description": "Instead of try: a JSON file with the commands." })
}

fn tools() -> Value {
    let commands_doc = "Edit commands, applied in order as one change (all or none). Each is an \
object with \"op\": \
{\"op\":\"add\",\"piece\":{\"kind\":\"room\",\"name\":\"hall\",\"x\":0,\"z\":0,\"w\":10,\"d\":8,\"h\":3.5,\"ceiling\":true}}, \
{\"op\":\"build\",\"group\":{\"kind\":\"adjoin\",\"name\":\"vault\",\"room\":\"hall\",\"side\":\"east\",\"w\":8,\"d\":6,\"door\":1.5}} (a room beside hall, with a door), \
{\"op\":\"add\",\"in\":\"vault\",\"piece\":{\"kind\":\"marker\",\"marker\":\"start\",\"x\":-3,\"z\":0,\"facing\":90}} (in: x, y and z count from the middle of its floor), \
{\"op\":\"add\",\"in\":\"hall\",\"piece\":{\"kind\":\"block\",\"x\":2,\"z\":1,\"w\":2,\"h\":1,\"d\":0.5,\"role\":\"cover\"}}, \
{\"op\":\"add\",\"piece\":{\"kind\":\"opening\",\"room\":\"hall\",\"side\":\"west\",\"offset\":0,\"width\":1.5,\"height\":2.5}}, \
{\"op\":\"build\",\"in\":\"hall\",\"group\":{\"kind\":\"stairway\",\"name\":\"st\",\"to_y\":4,\"up\":\"east\"}} (stairs, hole and rails), \
{\"op\":\"build\",\"group\":{\"kind\":\"railing\",\"points\":[[0,4,0],[5,4,0]],\"h\":1,\"bars\":0.4}} (bars 0: solid), \
{\"op\":\"build\",\"group\":{\"kind\":\"torch\",\"room\":\"hall\",\"side\":\"north\",\"offset\":2}}, \
{\"op\":\"build\",\"group\":{\"kind\":\"portals\",\"a\":{\"room\":\"hall\",\"front\":\"south\"},\"b\":{\"room\":\"vault\",\"x\":2,\"front\":\"west\"}}}, \
{\"op\":\"set\",\"name\":\"hall\",\"fields\":{\"w\":12}}, {\"op\":\"move\",\"names\":[\"hall\"],\"by\":[2,0,0]}, \
{\"op\":\"delete\",\"names\":[\"crate_1\"]}, {\"op\":\"rename\",\"name\":\"a\",\"to\":\"b\"}, \
{\"op\":\"duplicate\",\"names\":[\"hall\"],\"by\":[12,0,0]}, \
{\"op\":\"rotate\",\"names\":[\"hall\",\"crate_1\"],\"degrees\":90} (clockwise from above; about: [x,z]), \
{\"op\":\"scale\",\"names\":[\"crate_1\"],\"by\":[2,1,1]}, \
{\"op\":\"join\",\"names\":[\"hall\",\"annex\"]} (rooms that touch become one space, such as an L), \
{\"op\":\"move_corners\",\"name\":\"crate_1\",\"corners\":[[1,2,1]],\"by\":[0.5,0,0]} (corners by their place in the level; a block becomes a brush), \
{\"op\":\"clear\"} (deletes everything; put the adds after it to replace a level in one step), \
{\"op\":\"set_floor\",\"name\":\"Ground\",\"to\":\"Cellar\"}, {\"op\":\"add_floor\",\"name\":\"Upper\",\"y\":4}. \
More, with their fields in blockout_schema: player, remove_floor, set_material, and the pieces ramp, \
stairs, pillar, cut, brush, curve, lift, jump_pad, teleporter, lamp and note. \
Roles: solid, floor, wall, cover, climb, danger, water, blocker, deco. Sides and up: north (-z), south (+z), east (+x), west (-x). \
Marker types: start, spawn, goal, checkpoint, enemy, pickup, camera.";
    json!([
        {
            "name": "blockout_new",
            "description": "Make a new, empty level file.",
            "inputSchema": { "type": "object", "properties": {
                "file": file_prop(),
                "preset": { "type": "string", "enum": ["fps", "third_person", "platformer", "arena"], "description": "Player sizes. Default fps." },
                "name": { "type": "string", "description": "Level title." },
                "force": { "type": "boolean", "description": "Replace an existing file." }
            }, "required": ["file"] }
        },
        {
            "name": "blockout_edit",
            "description": "Change a level with a list of edit commands. Returns the names of new pieces that you did not name yourself, such as the parts of a group, and any new or fixed problems.",
            "inputSchema": { "type": "object", "properties": {
                "file": file_prop(),
                "commands": { "type": "array", "items": { "type": "object" }, "description": commands_doc },
                "commands_file": { "type": "string", "description": "Instead of commands: a JSON file with the list, such as one a script of yours wrote." },
                "play": { "type": "string", "description": "Also play the new level: all, or marker names with commas between them, as to of blockout_play. Saves a call." },
                "dry_run": { "type": "boolean", "description": "Check the result without saving." }
            }, "required": ["file"] }
        },
        {
            "name": "blockout_checkpoint",
            "description": "Keep a level to go back to. save keeps it as it is now under a name, list shows what was kept, restore goes back to one, and undo takes back the last blockout_edit or restore, or a blockout_new that replaced a file (again for the one before; up to 30). Save one before a large change.",
            "inputSchema": { "type": "object", "properties": {
                "file": file_prop(),
                "action": { "type": "string", "enum": ["save", "list", "restore", "undo"], "description": "Default list." },
                "name": { "type": "string", "description": "Name of the checkpoint, such as before_bridge. Without one, save takes a number." }
            }, "required": ["file"] }
        },
        {
            "name": "blockout_describe",
            "description": "A text summary of a level: rooms with sizes, doors and what they connect, other pieces, markers, notes and the check results. With names or near only those pieces, as JSON with every field, ready to change.",
            "inputSchema": { "type": "object", "properties": { "file": file_prop(), "names": { "type": "array", "items": { "type": "string" }, "description": "Only these pieces, and the openings of rooms among them." }, "near": { "description": "Only the pieces near this one, by name, or near a point [x, y, z].", "anyOf": [{ "type": "string" }, { "type": "array", "items": { "type": "number" } }] }, "radius": { "type": "number", "description": "How near, in metres (default 3)." }, "try": try_prop(), "try_file": try_file_prop() } }
        },
        {
            "name": "blockout_check",
            "description": "Run the checks: can the player reach the goal and every checkpoint and pickup, and if not, what is in the way; gaps too wide to jump, doors too narrow, slopes too steep, stairs that run into a ceiling, places with no way out, long falls on the way to the goal, floating or overlapping pieces, storeys that do not meet, dark rooms, falls out of the level. Also the fastest way to the goal and another one, with the rooms they go through, and the largest places not reached. Problems are numbered as in the rendered plan.",
            "inputSchema": { "type": "object", "properties": { "file": file_prop(), "try": try_prop(), "try_file": try_file_prop() } }
        },
        {
            "name": "blockout_render",
            "description": "Draw the level as an image. View plan (top-down, labelled, with reach in green and red, the route in blue and numbered problems; needs no GPU), top, iso (3D overview), eye:<marker> (what the player sees from a marker), camera:<marker>, room:<name> (a room from its corner), or at:x,y,z>x,y,z (a camera at the first point looking toward the second). views draws several in one call. With light true, as play mode shows it.",
            "inputSchema": { "type": "object", "properties": {
                "file": file_prop(),
                "try": try_prop(), "try_file": try_file_prop(),
                "view": { "type": "string", "description": "plan (default), plan:<floor name>, top, iso, eye:<marker name>, camera:<marker name>, room:<room name>, at:x,y,z>x,y,z or at:x,y,z,facing,pitch." },
                "views": { "type": "array", "items": { "type": "string" }, "description": "Instead of view: several, up to 12, each its own smaller picture. floors stands for the plan of every floor, rooms for every room with walls, from its corner: [\"floors\"], [\"iso\", \"room:hall\"]." },
                "width": { "type": "integer" }, "height": { "type": "integer" },
                "floor": { "type": "string", "description": "Plan view: only this floor (storey), by name, with the outlines of the one below. blockout_describe lists the floors." },
                "cut": { "type": "number", "description": "Plan view: only shapes whose bottom is below this height." },
                "labels": { "type": "boolean", "description": "Write piece names (default true)." },
                "checks": { "type": "boolean", "description": "Draw the check results (default true)." },
                "blockers": { "type": "boolean", "description": "Draw blockers, the walls the player does not see (default true). Levels from Quake III Arena have many." },
                "materials": { "type": "boolean", "description": "Draw the level's materials (default true). False shows every piece in the colour of its role. The plan never shows them." },
                "light": { "type": "boolean", "description": "3D views: draw it as play mode does, with sun, sky and the light of lamps, and without markers and checks. Use it to see whether rooms are lit (default false: even, bright light)." },
                "highlight": { "type": "array", "items": { "type": "string" }, "description": "Pieces to outline." },
                "out": { "type": "string", "description": "Also save the PNG here. With several views, each gets its view in the name." }
            } }
        },
        {
            "name": "blockout_diff",
            "description": "Draw what changed in a level: added pieces in green, removed in red, changed in amber. Compares with \"old\" (another level file) or with the file as it was when this session first touched it.",
            "inputSchema": { "type": "object", "properties": {
                "file": file_prop(),
                "old": { "type": "string", "description": "An earlier version of the level file." },
                "checkpoint": { "type": "string", "description": "Compare with this checkpoint." }
            }, "required": ["file"] }
        },
        {
            "name": "blockout_play",
            "description": "Run a headless player through the level with real movement physics, along the checks' route to the goal (or the given points). It starts at the start marker, not at the first point, unless from says otherwise. Reports whether it got through, where it got stuck or fell, and the time beside the time the checks expect; much longer means it was held up, and it says where and which piece was in its way.",
            "inputSchema": { "type": "object", "properties": {
                "file": file_prop(),
                "try": try_prop(), "try_file": try_file_prop(),
                "route": { "type": "array", "items": { "type": "array", "items": { "type": "number" } }, "description": "Points [x, y, z] to go through, in straight lines: it does not find its way around things between them. Default: the route from the checks." },
                "to": { "type": "string", "description": "Instead of the route: marker names with commas between them, or all. One run to each; says which were reached, and draws the floors where those that failed ended, with their ways. All is what the player must reach (goal, checkpoints, pickups, spawns): name enemies to try them." },
                "from": { "description": "Where to start: a marker name, or a point [x, y, z] at the feet. Default: the start marker.", "anyOf": [{ "type": "string" }, { "type": "array", "items": { "type": "number" } }] },
                "walk": { "type": "boolean", "description": "Walk instead of run." },
                "trail": { "type": "boolean", "description": "Show its way also when all went well: the points and a picture (default false: only when it did not)." }
            } }
        },
        {
            "name": "blockout_import",
            "description": "Turn a level of Quake III Arena (.bsp, .map, or a .pk3 or folder with several) into a level file, or into one file each.",
            "inputSchema": { "type": "object", "properties": {
                "from": { "type": "string", "description": "The .bsp, .map or .pk3 file, or a folder with .pk3 files." },
                "level": { "type": "string", "description": "Only this level, by name." },
                "out": { "type": "string", "description": "The .blockout.json file to write, or a folder for several levels." },
                "force": { "type": "boolean", "description": "Replace existing files." }
            }, "required": ["from", "out"] }
        },
        {
            "name": "blockout_export",
            "description": "Export the level as glTF binary (.glb) for Unreal, Unity, Godot or Blender. Pieces become named meshes; markers become named empty objects.",
            "inputSchema": { "type": "object", "properties": {
                "file": file_prop(),
                "out": { "type": "string", "description": "Path of the .glb to write." }
            }, "required": ["file", "out"] }
        },
        {
            "name": "blockout_schema",
            "description": "The level format: every field of the pieces, groups and edit commands, with its default and what it is. Ask for the ones you need with names; everything is about 14 KB.",
            "inputSchema": { "type": "object", "properties": {
                "names": { "type": "string", "description": "Only these, with commas between them: kinds of pieces (room, stairs), groups (stairway, railing), commands (set, add_floor), or player, material, skin, role." },
                "json": { "type": "boolean", "description": "The full JSON Schema instead (large)." }
            } }
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_answers_initialize_and_lists_its_tools() {
        let mut s = Server::default();
        let r = s
            .handle(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}))
            .unwrap();
        assert_eq!(r["result"]["serverInfo"]["name"], "blockout");
        assert!(
            s.handle(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
                .is_none()
        );
        let r = s
            .handle(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))
            .unwrap();
        assert!(r["result"]["tools"].as_array().unwrap().len() >= 8);
    }

    #[test]
    fn an_agent_can_build_a_level_and_see_its_plan() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("t.blockout.json");
        let f = file.to_str().unwrap();
        let mut s = Server::default();
        let call = |s: &mut Server, name: &str, args: Value| {
            s.handle(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":name,"arguments":args}}))
                .unwrap()["result"]
                .clone()
        };
        let r = call(&mut s, "blockout_new", json!({"file": f}));
        assert_eq!(r["isError"], false, "{r}");
        let r = call(
            &mut s,
            "blockout_edit",
            json!({"file": f, "commands": [
                {"op":"add","piece":{"kind":"room","name":"hall"}},
                {"op":"add","piece":{"kind":"marker","marker":"start","name":"start"}}
            ]}),
        );
        assert_eq!(r["isError"], false, "{r}");
        let r = call(&mut s, "blockout_render", json!({"file": f}));
        assert_eq!(r["content"][0]["type"], "image", "{r}");
        let r = call(&mut s, "blockout_diff", json!({"file": f}));
        assert_eq!(r["isError"], false, "{r}");
        let r = call(
            &mut s,
            "blockout_edit",
            json!({"file": f, "commands": [{"op":"set","name":"nope","fields":{}}]}),
        );
        assert_eq!(r["isError"], true);
    }

    #[test]
    fn an_agent_can_look_up_one_piece_and_run_from_anywhere() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("t.blockout.json");
        let f = file.to_str().unwrap();
        let mut s = Server::default();
        let help = s
            .call("blockout_schema", &json!({"names": "stairs, stairway"}))
            .unwrap();
        let help = help[0]["text"].as_str().unwrap().to_string();
        assert!(help.contains("stairs: ") && help.contains("rails = true"));
        assert!(!help.contains("teleporter: "), "{help}");
        s.call("blockout_new", &json!({"file": f})).unwrap();
        s.call(
            "blockout_edit",
            &json!({"file": f, "commands": [
                {"op":"add","piece":{"kind":"room","name":"hall","w":12,"d":12}},
                {"op":"add","piece":{"kind":"marker","marker":"start","name":"start","x":-4}},
                {"op":"add","piece":{"kind":"marker","marker":"goal","name":"goal","x":4}},
                {"op":"add","piece":{"kind":"marker","marker":"enemy","name":"orc","z":4}},
            ]}),
        )
        .unwrap();
        let mut play = |args: Value| {
            let mut all = json!({"file": f});
            all.as_object_mut()
                .unwrap()
                .extend(args.as_object().unwrap().clone());
            let out = s.call("blockout_play", &all).unwrap();
            let text = out[0]["text"].as_str().unwrap().to_string();
            serde_json::from_str::<Value>(&text).unwrap()
        };
        let all = play(json!({"to": "all"}));
        assert_eq!(all["reached"], 1, "{all}");
        assert_eq!(all["not_tried"]["enemies"][0], "orc", "{all}");
        for from in [json!("orc"), json!([0, 0, 4]), json!("0, 0, 4")] {
            let r = play(json!({"from": from}));
            assert_eq!(r["complete"], true, "{r}");
            assert!(r["trail"].is_null(), "the picture shows it: {r}");
            assert!(r["expected_seconds"].as_f64().unwrap() > 0.5, "{r}");
        }
    }

    /// A server, a level file in a new folder, and what a tool answers.
    fn with_file() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("t.blockout.json");
        let f = file.to_str().unwrap().to_string();
        (dir, f)
    }

    fn said(out: &[Value]) -> String {
        let all = out.iter().filter_map(|v| v["text"].as_str());
        all.collect::<Vec<_>>().join("\n")
    }

    fn hall() -> Value {
        json!([
            {"op":"add","piece":{"kind":"room","name":"hall","w":12,"d":12,"ceiling":true}},
            {"op":"add","piece":{"kind":"marker","marker":"start","name":"start","x":-4}},
            {"op":"add","piece":{"kind":"marker","marker":"goal","name":"goal","x":4}},
        ])
    }

    #[test]
    fn commands_can_be_tried_without_a_change_to_the_file_or_without_a_file() {
        let (_dir, f) = with_file();
        let mut s = Server::default();
        s.call("blockout_new", &json!({"file": f})).unwrap();
        s.call("blockout_edit", &json!({"file": f, "commands": hall()}))
            .unwrap();
        let before = std::fs::read_to_string(&f).unwrap();
        let wall =
            json!([{"op":"add","piece":{"kind":"block","name":"wall","w":0.3,"d":12,"h":3}}]);
        let out = s
            .call("blockout_check", &json!({"file": f, "try": wall}))
            .unwrap();
        assert!(said(&out).contains("wall is in the way"), "{}", said(&out));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), before);
        // A level made only of the commands.
        let out = s.call("blockout_play", &json!({"try": hall()})).unwrap();
        assert!(said(&out).contains("\"complete\":true"), "{}", said(&out));
        let err = s.call("blockout_check", &json!({})).unwrap_err();
        assert!(err.to_string().contains("try"), "{err}");
    }

    #[test]
    fn an_agent_can_go_back_to_a_checkpoint_and_undo() {
        let (_dir, f) = with_file();
        let mut s = Server::default();
        s.call("blockout_new", &json!({"file": f})).unwrap();
        s.call("blockout_edit", &json!({"file": f, "commands": hall()}))
            .unwrap();
        let mut keep = |action: &str, name: &str| {
            let args = json!({"file": f, "action": action, "name": name});
            said(&s.call("blockout_checkpoint", &args).unwrap())
        };
        keep("save", "whole");
        assert!(keep("list", "").contains("whole: 3 pieces"));
        ops::edit(
            Path::new(&f),
            &ops::parse_commands(r#"{"op":"clear"}"#).unwrap(),
            false,
        )
        .unwrap();
        assert!(keep("restore", "whole").contains("3 came back"));
        assert!(keep("undo", "").contains("3 went away"));
        assert!(keep("undo", "").contains("3 came back"));
        let args = json!({"file": f, "checkpoint": "whole"});
        assert!(said(&s.call("blockout_diff", &args).unwrap()).contains("Added: []"));
    }

    #[test]
    fn one_call_draws_every_floor_and_long_lists_of_names_are_cut() {
        let (dir, f) = with_file();
        let mut s = Server::default();
        s.call("blockout_new", &json!({"file": f})).unwrap();
        let mut all: Vec<Value> = (0..30)
            .map(|i| json!({"op":"add","piece":{"kind":"block","x":i * 2,"z":20}}))
            .collect();
        all.extend(hall().as_array().unwrap().clone());
        all.push(json!({"op":"add","piece":{"kind":"room","name":"up","y":3.9,"w":12,"d":12}}));
        let list = dir.path().join("list.json");
        std::fs::write(&list, Value::Array(all).to_string()).unwrap();
        let out = s
            .call("blockout_edit", &json!({"file": f, "commands_file": list}))
            .unwrap();
        assert!(said(&out).contains("block_1 to 30"), "{}", said(&out));
        let out = s
            .call("blockout_render", &json!({"file": f, "views": ["floors"]}))
            .unwrap();
        let images = out.iter().filter(|v| v["type"] == "image").count();
        assert_eq!(images, 2);
        assert!(said(&out).contains("plan:Ground"), "{}", said(&out));
        // Problems are one line each.
        let high = json!([{"op":"add","piece":{"kind":"block","name":"high","y":9,"x":-3}}]);
        let out = s
            .call(
                "blockout_edit",
                &json!({"file": f, "commands": high, "dry_run": true, "play": "all"}),
            )
            .unwrap();
        assert!(
            said(&out).contains("\"warning [floating]: "),
            "{}",
            said(&out)
        );
        assert!(said(&out).contains("\"reached\":1"), "{}", said(&out));
        // Each saved picture has its own name.
        let png = dir.path().join("p.png");
        let args = json!({"file": f, "views": ["plan", "plan:Ground"], "out": png});
        s.call("blockout_render", &args).unwrap();
        assert!(dir.path().join("p-1-plan.png").exists());
        assert!(dir.path().join("p-2-plan-Ground.png").exists());
    }

    #[test]
    fn an_agent_sees_the_parts_of_a_group_and_the_pieces_near_another() {
        let (_dir, f) = with_file();
        let mut s = Server::default();
        s.call("blockout_new", &json!({"file": f})).unwrap();
        let all = json!([
            {"op":"add","piece":{"kind":"room","name":"hall","x":20,"y":3,"w":12,"d":12}},
            {"op":"add","in":"hall","piece":{"kind":"marker","marker":"start","name":"start","x":-4}},
            {"op":"build","in":"hall","group":{"kind":"stairway","name":"st","to_y":4,"up":"east"}},
        ]);
        let out = s
            .call("blockout_edit", &json!({"file": f, "commands": all}))
            .unwrap();
        let parts = "st and st_hole, _rail_right, _rail_left, _rail_back";
        assert!(said(&out).contains(parts), "{}", said(&out));
        let args = json!({"file": f, "near": "start", "radius": 0.5});
        let out = said(&s.call("blockout_describe", &args).unwrap());
        assert!(
            out.contains("\"name\":\"start\",\"marker\":\"start\",\"x\":16.0"),
            "{out}"
        );
        assert!(out.contains("hall") && !out.contains("st_hole"), "{out}");
        let args = json!({"file": f, "names": ["st"]});
        let out = said(&s.call("blockout_describe", &args).unwrap());
        assert!(
            out.starts_with("{\"kind\":\"stairs\"") && out.lines().count() == 1,
            "{out}"
        );
        // Its way, when asked for.
        let args = json!({"file": f, "to": "start", "trail": true});
        let out = said(&s.call("blockout_play", &args).unwrap());
        assert!(out.contains("\"trail\""), "{out}");
    }
}

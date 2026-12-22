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
use blockout_core::Pictures;
use blockout_core::level::{Level, Preset};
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
                let commands = match &args["commands"] {
                    Value::String(s) => ops::parse_commands(s)?,
                    v @ (Value::Array(_) | Value::Object(_)) => {
                        ops::parse_commands(&serde_json::to_string(v)?)?
                    }
                    _ => bail!("missing \"commands\": a list of edit commands"),
                };
                let out = ops::edit(&f, &commands, args["dry_run"].as_bool().unwrap_or(false))?;
                Ok(text(serde_json::to_string_pretty(&out)?))
            }
            "blockout_describe" => {
                let f = file()?;
                self.remember(&f);
                Ok(text(ops::describe_file(&f)?))
            }
            "blockout_check" => {
                let f = file()?;
                self.remember(&f);
                let (_, report) = ops::check_file(&f)?;
                Ok(text(ops::report_text(&report)))
            }
            "blockout_render" => {
                let f = file()?;
                self.remember(&f);
                let level = Level::load(&f)?;
                let mut r = ops::RenderArgs::default();
                if let Some(v) = args["view"].as_str() {
                    r.view = v.to_string();
                }
                r.width = args["width"].as_u64().unwrap_or(0) as u32;
                r.height = args["height"].as_u64().unwrap_or(0) as u32;
                if r.view != "plan" && r.width == 0 {
                    (r.width, r.height) = (1280, 800);
                }
                r.cut = args["cut"].as_f64().map(|c| c as f32);
                r.floor = args["floor"].as_str().map(String::from);
                r.light = args["light"].as_bool().unwrap_or(false);
                r.labels = args["labels"].as_bool().unwrap_or(true);
                r.checks = args["checks"].as_bool().unwrap_or(true);
                r.blockers = args["blockers"].as_bool().unwrap_or(true);
                let materials = args["materials"].as_bool().unwrap_or(true);
                r.pictures = materials.then(|| Pictures::beside(&f));
                if let Some(h) = args["highlight"].as_array() {
                    r.highlight = h
                        .iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect();
                }
                let png = ops::render(&level, &r)?;
                let mut out = vec![image(&png)];
                if let Some(p) = args["out"].as_str() {
                    std::fs::write(p, &png).with_context(|| p.to_string())?;
                    out.push(json!({ "type": "text", "text": format!("Also saved to {p}.") }));
                }
                Ok(out)
            }
            "blockout_diff" => {
                let f = file()?;
                let new = Level::load(&f)?;
                let old = match args["old"].as_str() {
                    Some(p) => Level::load(Path::new(p))?,
                    None => self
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
                let f = file()?;
                let level = Level::load(&f)?;
                let run = !args["walk"].as_bool().unwrap_or(false);
                // A marker, or a point as a list or as text.
                let from = match &args["from"] {
                    Value::Null => None,
                    Value::String(s) => Some(s.clone()),
                    v => Some(v.to_string().replace(['[', ']'], "")),
                };
                let from = from.as_deref();
                if let Some(to) = args["to"].as_str() {
                    let runs = crate::play::play_to(&level, to, from, run)?;
                    let mut out = text(runs.text);
                    if !runs.failed.is_empty()
                        && let Ok(png) = crate::play::trail_png(&level, &runs.failed)
                    {
                        out.push(image(&png));
                    }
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
                let mut out = vec![json!({
                    "type": "text",
                    "text": crate::play::summary(&run).to_string(),
                })];
                if let Ok(png) =
                    crate::play::trail_png(&level, std::slice::from_ref(&run.result.trail))
                {
                    out.push(image(&png));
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

Storeys: a room's y is the top of its floor. Floors and ceilings are 0.2 m thick, below y and above \
y + h, so under a storey H higher, a room with a ceiling needs h = H - 0.4. Stairs up need a hole \
through the ceiling and the floor over them: the command build with the group stairway adds stairs, \
hole and rails in one go. There are also the groups railing, torch and portals. Each level begins \
with one floor, named Ground, that set_floor can rename; the others follow from the heights of the \
rooms, or add_floor adds them.

Light: a level without lamps has daylight everywhere. With the first lamp, closed rooms that no \
lamp is near are dark in play mode; blockout_check says which, and blockout_render with light true \
shows it.

Workflow: blockout_new, then blockout_edit with a list of commands (large lists are fine; one that \
fails changes nothing, and says every command that is wrong), then blockout_render (view plan, one \
floor at a time) and blockout_check, and fix the problems. A level needs a start marker, and usually \
a goal marker. Then blockout_play: once as it is, and once with to: all. The checks know where the \
player can walk and jump; play tries it with real movement. To build a level anew, send clear and \
all the adds in one blockout_edit. blockout_schema tells the fields of a piece, group or command. \
The Blockout app reloads the file when it changes, so a person watching sees each edit.";

fn file_prop() -> Value {
    json!({ "type": "string", "description": "Path of the .blockout.json level file." })
}

fn tools() -> Value {
    let commands_doc = "Edit commands, applied in order as one change (all or none). Each is an \
object with \"op\": \
{\"op\":\"add\",\"piece\":{\"kind\":\"room\",\"name\":\"hall\",\"x\":0,\"z\":0,\"w\":10,\"d\":8,\"h\":3.5}}, \
{\"op\":\"add\",\"piece\":{\"kind\":\"opening\",\"room\":\"hall\",\"side\":\"east\",\"offset\":0,\"width\":1.5,\"height\":2.5}}, \
{\"op\":\"add\",\"piece\":{\"kind\":\"block\",\"x\":2,\"y\":0,\"z\":1,\"w\":2,\"h\":1,\"d\":0.5,\"role\":\"cover\"}}, \
{\"op\":\"add\",\"piece\":{\"kind\":\"stairs\",\"x\":0,\"z\":3,\"w\":2,\"d\":5,\"h\":3,\"up\":\"north\"}}, \
{\"op\":\"add\",\"piece\":{\"kind\":\"marker\",\"marker\":\"start\",\"x\":-3,\"y\":0,\"z\":0,\"facing\":90}}, \
{\"op\":\"set\",\"name\":\"hall\",\"fields\":{\"w\":12}}, {\"op\":\"move\",\"names\":[\"hall\"],\"by\":[2,0,0]}, \
{\"op\":\"build\",\"group\":{\"kind\":\"stairway\",\"name\":\"st\",\"x\":0,\"y\":0,\"z\":0,\"to_y\":4,\"up\":\"east\"}} (stairs, hole and rails), \
{\"op\":\"build\",\"group\":{\"kind\":\"railing\",\"points\":[[0,4,0],[5,4,0]],\"h\":1,\"bars\":0.4}} (bars 0: solid), \
{\"op\":\"build\",\"group\":{\"kind\":\"torch\",\"room\":\"hall\",\"side\":\"north\",\"offset\":2}}, \
{\"op\":\"build\",\"group\":{\"kind\":\"portals\",\"a\":{\"x\":0,\"y\":0,\"z\":0,\"front\":\"south\"},\"b\":{\"x\":20,\"y\":4,\"z\":0,\"front\":\"west\"}}}, \
{\"op\":\"clear\"} (deletes everything; put the adds after it to replace a level in one step), \
{\"op\":\"delete\",\"names\":[\"crate_1\"]}, {\"op\":\"rename\",\"name\":\"a\",\"to\":\"b\"}, \
{\"op\":\"duplicate\",\"names\":[\"hall\"],\"by\":[12,0,0]}, {\"op\":\"player\",\"preset\":\"platformer\",\"fields\":{\"jump\":2}}, \
{\"op\":\"add_floor\",\"name\":\"Upper\",\"y\":3.7} (both optional), \
{\"op\":\"set_floor\",\"name\":\"Upper\",\"to\":\"Attic\",\"y\":4} (its pieces move with it), \
{\"op\":\"remove_floor\",\"name\":\"Upper\"} (its pieces stay). \
{\"op\":\"add\",\"piece\":{\"kind\":\"jump_pad\",\"x\":0,\"z\":6,\"to_x\":0,\"to_y\":6,\"to_z\":0}} (to is the top of the throw), \
{\"op\":\"add\",\"piece\":{\"kind\":\"teleporter\",\"x\":4,\"z\":0,\"to_x\":-20,\"to_y\":0,\"to_z\":8,\"facing\":90}}, \
{\"op\":\"add\",\"piece\":{\"kind\":\"lift\",\"x\":9,\"y\":0,\"z\":0,\"to_x\":9,\"to_y\":4,\"to_z\":0,\"seconds\":2}}. \
Materials are optional: {\"op\":\"set_material\",\"material\":{\"name\":\"brick\",\"image\":\"textures/brick.jpg\",\"size\":2}} \
(the image lies in the folder of the level file), then {\"op\":\"set\",\"name\":\"block_1\",\"fields\":{\"skins\":[{\"material\":\"brick\"}, \
{\"material\":\"tile\",\"to\":[0,1,0]}]}} (to is the side that faces that way; only blocks, ramps and brushes have skins, not rooms, stairs or pillars), or on a curve \
{\"material\":\"brick\"}; {\"op\":\"remove_material\",\"name\":\"brick\"}. \
Roles: solid, floor, wall, cover, climb, danger, water, blocker, deco. Sides and up: north (-z), south (+z), east (+x), west (-x). \
Marker types: start, spawn, goal, checkpoint, enemy, pickup, camera. Call blockout_schema for the fields of a piece, group or command.";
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
            "description": "Change a level with a list of edit commands. Returns the names of created pieces and any new or fixed problems.",
            "inputSchema": { "type": "object", "properties": {
                "file": file_prop(),
                "commands": { "type": "array", "items": { "type": "object" }, "description": commands_doc },
                "dry_run": { "type": "boolean", "description": "Check the result without saving." }
            }, "required": ["file", "commands"] }
        },
        {
            "name": "blockout_describe",
            "description": "A text summary of a level: rooms with sizes, doors and what they connect, other pieces, markers, notes and the check results.",
            "inputSchema": { "type": "object", "properties": { "file": file_prop() }, "required": ["file"] }
        },
        {
            "name": "blockout_check",
            "description": "Run the checks: can the player reach the goal and every checkpoint and pickup, and if not, what is in the way; gaps too wide to jump, doors too narrow, slopes too steep, stairs that run into a ceiling, places with no way out, long falls on the way to the goal, floating or overlapping pieces, storeys that do not meet, dark rooms, falls out of the level. Also the fastest way to the goal and another one, with the rooms they go through, and the largest places not reached. Problems are numbered as in the rendered plan.",
            "inputSchema": { "type": "object", "properties": { "file": file_prop() }, "required": ["file"] }
        },
        {
            "name": "blockout_render",
            "description": "Draw the level as an image. View plan (top-down, labelled, with reach in green and red, the route in blue and numbered problems; needs no GPU), top, iso (3D overview), eye:<marker> (what the player sees from a marker), camera:<marker>, or at:x,y,z>x,y,z (a camera at the first point looking toward the second). With light true, as play mode shows it.",
            "inputSchema": { "type": "object", "properties": {
                "file": file_prop(),
                "view": { "type": "string", "description": "plan (default), top, iso, eye:<marker name>, camera:<marker name>, at:x,y,z>x,y,z or at:x,y,z,facing,pitch." },
                "width": { "type": "integer" }, "height": { "type": "integer" },
                "floor": { "type": "string", "description": "Plan view: only this floor (storey), by name, with the outlines of the one below. blockout_describe lists the floors." },
                "cut": { "type": "number", "description": "Plan view: only shapes whose bottom is below this height." },
                "labels": { "type": "boolean", "description": "Write piece names (default true)." },
                "checks": { "type": "boolean", "description": "Draw the check results (default true)." },
                "blockers": { "type": "boolean", "description": "Draw blockers, the walls the player does not see (default true). Levels from Quake III Arena have many." },
                "materials": { "type": "boolean", "description": "Draw the level's materials (default true). False shows every piece in the colour of its role. The plan never shows them." },
                "light": { "type": "boolean", "description": "3D views: draw it as play mode does, with sun, sky and the light of lamps, and without markers and checks. Use it to see whether rooms are lit (default false: even, bright light)." },
                "highlight": { "type": "array", "items": { "type": "string" }, "description": "Pieces to outline." },
                "out": { "type": "string", "description": "Also save the PNG here." }
            }, "required": ["file"] }
        },
        {
            "name": "blockout_diff",
            "description": "Draw what changed in a level: added pieces in green, removed in red, changed in amber. Compares with \"old\" (another level file) or with the file as it was when this session first touched it.",
            "inputSchema": { "type": "object", "properties": {
                "file": file_prop(),
                "old": { "type": "string", "description": "An earlier version of the level file." }
            }, "required": ["file"] }
        },
        {
            "name": "blockout_play",
            "description": "Run a headless player through the level with real movement physics, along the checks' route to the goal (or the given points). It starts at the start marker, not at the first point, unless from says otherwise. Reports whether it got through, where it got stuck or fell, and the time beside the time the checks expect; much longer means it was held up.",
            "inputSchema": { "type": "object", "properties": {
                "file": file_prop(),
                "route": { "type": "array", "items": { "type": "array", "items": { "type": "number" } }, "description": "Points [x, y, z] to go through. Default: the route from the checks." },
                "to": { "type": "string", "description": "Instead of the route: marker names with commas between them, or all. One run to each; says which were reached, and draws the way of those that failed. All is what the player must reach (goal, checkpoints, pickups, spawns): name enemies to try them." },
                "from": { "description": "Where to start: a marker name, or a point [x, y, z] at the feet. Default: the start marker.", "anyOf": [{ "type": "string" }, { "type": "array", "items": { "type": "number" } }] },
                "walk": { "type": "boolean", "description": "Walk instead of run." }
            }, "required": ["file"] }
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
            assert_eq!(r["trail"][0][2], 4.0, "{r}");
            assert!(r["expected_seconds"].as_f64().unwrap() > 0.5, "{r}");
        }
    }
}

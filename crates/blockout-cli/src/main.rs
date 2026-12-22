//! blockout-cli: Blockout from the command line, and its MCP server for AI
//! agents. Every command works on a `.blockout.json` level file; edits go
//! through the same command list as the app, so an open Blockout window
//! reloads the file and shows the change.

mod import;
mod mcp;
mod ops;
mod play;
mod views;

use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context as _, Result, bail};
use blockout_core::Pictures;
use blockout_core::level::{Level, Preset};

const USAGE: &str = "Usage: blockout-cli <command> [options]

Commands:
  new <file> [--preset fps|third_person|platformer|arena] [--name <title>] [--force]
      Make an empty level.
  edit <file> [<commands.json> | -] [--cmd '<json>'] [--dry-run]
      Apply edits (one command or a list) as one change. Prints what changed
      and any new problems, as JSON.
  checkpoint <file> [list | save [<name>] | restore <name> | undo]
      Keep the level to go back to, go back, or take back the last change
      made by edit, new or restore.
  describe <file> [--names <name,name>] [--near <piece | x,y,z> [--radius <m>]]
      A short text summary: rooms, connections, pieces, markers, checks. With
      --names or --near only those pieces, as JSON with all their fields.
  check <file> [--json]
      Run the checks. Exit code 1 when there are errors.
  render <file> --out <png> [--view plan|top|iso|eye:<marker>|camera:<marker>|
         room:<name>|at:<x,y,z>x,y,z>|at:<x,y,z,facing,pitch>] [--light]
         [--size <w>x<h>] [--floor <name>] [--cut <height>] [--no-labels] [--no-checks]
         [--no-blockers] [--no-materials] [--highlight <name,name>]
      Draw the level. The plan view needs no graphics card. room: looks into
      a room from its corner. at: is a camera anywhere, from a point toward
      another. --light draws a 3D view as play
      mode does, with the light of lamps.
  diff <old> <new> --out <png>
      Draw what changed: added green, removed red, changed amber.
  play <file> [--route <points.json>] [--to <marker,marker|all>]
       [--from <marker | x,y,z>] [--out <png>] [--walk]
      Run a headless player along the route from the checks (or the given
      points, [[x,y,z],...]). Prints where it got to, as JSON. With --to it
      goes to each of these markers in a run of its own; all is every marker
      the player must reach, so no enemies. It starts at the start marker,
      or at --from. --out draws its way (with --to, of the runs that failed).
  import <file | folder> --out <file | folder> [--map <name>] [--force]
      Turn levels of Quake III Arena (.bsp, .map or .pk3) into level files.
  export <file> --out <glb>
      Export for game engines and Blender (glTF binary).
  format [<name,name>]
      The level format in words: every field of the pieces, groups and edit
      commands, or only of these (room, stairs, stairway, set, player...).
  schema
      The same as JSON Schema, for programs.
  mcp
      Run as an MCP server on stdin and stdout, for AI agents.

  describe, check, render and play also take --try '<json>' or
  --try <commands.json>: edit commands done to a copy first, so you see what
  they would do. The file stays as it is.

  -V, --version   print the version
  -h, --help      print this help

Level files: axes x east, y up, z south; metres. See `format`.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("blockout-cli: {err:#}");
            ExitCode::from(2)
        }
    }
}

/// Parsed options: positional arguments and `--flag [value]`.
struct Args {
    pos: Vec<String>,
    flags: HashMap<String, Option<String>>,
}

/// Flags that take no value.
const SWITCHES: &[&str] = &[
    "force",
    "json",
    "dry-run",
    "no-labels",
    "no-checks",
    "no-blockers",
    "no-materials",
    "light",
    "walk",
    "help",
];

impl Args {
    fn parse(args: &[String]) -> Result<Self> {
        let mut pos = Vec::new();
        let mut flags = HashMap::new();
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            if let Some(name) = a.strip_prefix("--") {
                if let Some((k, v)) = name.split_once('=') {
                    flags.insert(k.to_string(), Some(v.to_string()));
                } else if SWITCHES.contains(&name) {
                    flags.insert(name.to_string(), None);
                } else if i + 1 >= args.len() {
                    bail!("--{name} wants a value after it");
                } else {
                    flags.insert(name.to_string(), Some(args[i + 1].clone()));
                    i += 1;
                }
            } else {
                pos.push(a.clone());
            }
            i += 1;
        }
        Ok(Self { pos, flags })
    }

    fn has(&self, k: &str) -> bool {
        self.flags.contains_key(k)
    }

    fn get(&self, k: &str) -> Option<&str> {
        self.flags.get(k).and_then(|v| v.as_deref())
    }

    fn file(&self, i: usize, what: &str) -> Result<PathBuf> {
        self.pos
            .get(i)
            .map(PathBuf::from)
            .with_context(|| format!("missing {what}"))
    }

    /// The level in the first file, with the commands of `--try` done to it.
    fn level(&self) -> Result<Level> {
        let trying = match self.get("try") {
            Some(t) if t.trim_start().starts_with(['[', '{']) => ops::parse_commands(t)?,
            Some(p) => {
                let text = std::fs::read_to_string(p).with_context(|| p.to_string())?;
                ops::parse_commands(&text)?
            }
            None => Vec::new(),
        };
        ops::open(Some(&self.file(0, "<file>")?), &trying)
    }

    fn out(&self) -> Result<PathBuf> {
        self.get("out")
            .map(PathBuf::from)
            .context("missing --out <file>")
    }
}

fn run(args: &[String]) -> Result<ExitCode> {
    let Some(cmd) = args.first() else {
        println!("{USAGE}");
        return Ok(ExitCode::from(2));
    };
    let a = Args::parse(&args[1..])?;
    match cmd.as_str() {
        "-V" | "--version" => println!("blockout-cli {}", env!("CARGO_PKG_VERSION")),
        "-h" | "--help" | "help" => println!("{USAGE}"),
        "new" => {
            let preset = match a.get("preset") {
                Some(p) => Preset::parse(p).with_context(|| format!("unknown preset {p:?}"))?,
                None => Preset::Fps,
            };
            let msg = ops::new_level(
                &a.file(0, "<file>")?,
                preset,
                a.get("name").unwrap_or(""),
                a.has("force"),
            )?;
            println!("{msg}");
        }
        "edit" => {
            let file = a.file(0, "<file>")?;
            let text = if let Some(c) = a.get("cmd") {
                c.to_string()
            } else {
                match a.pos.get(1).map(String::as_str) {
                    None | Some("-") => {
                        let mut s = String::new();
                        std::io::stdin().read_to_string(&mut s)?;
                        s
                    }
                    Some(p) => std::fs::read_to_string(p).with_context(|| p.to_string())?,
                }
            };
            let commands = ops::parse_commands(&text)?;
            let out = ops::edit(&file, &commands, a.has("dry-run"))?;
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        "checkpoint" => {
            let action = a.pos.get(1).map_or("list", String::as_str);
            let name = a.pos.get(2..).unwrap_or_default().join(" ");
            println!("{}", ops::checkpoint(&a.file(0, "<file>")?, action, &name)?);
        }
        "describe" if a.has("names") || a.has("near") => {
            let names: Vec<&str> = a
                .get("names")
                .map_or(Vec::new(), |n| n.split(',').collect());
            let radius = a.get("radius").unwrap_or("3").parse();
            let radius = radius.context("--radius wants metres")?;
            let level = a.level()?;
            println!("{}", ops::pieces(&level, &names, a.get("near"), radius)?);
        }
        "describe" => print!("{}", ops::describe_level(&a.level()?)),
        "check" => {
            let report = blockout_core::check(&a.level()?);
            if a.has("json") {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print!("{}", ops::report_text(&report));
            }
            if report.errors() > 0 {
                return Ok(ExitCode::from(1));
            }
        }
        "render" => {
            let file = a.file(0, "<file>")?;
            let level = a.level()?;
            let mut args = render_args(&a)?;
            args.pictures = (!a.has("no-materials")).then(|| Pictures::beside(&file));
            let png = ops::render(&level, &args)?;
            let out = a.out()?;
            write(&out, &png)?;
            println!("Wrote {}.", out.display());
        }
        "diff" => {
            let old = Level::load(&a.file(0, "<old>")?)?;
            let new = Level::load(&a.file(1, "<new>")?)?;
            let png = ops::diff(&old, &new, &render_args(&a)?)?;
            let out = a.out()?;
            write(&out, &png)?;
            println!("Wrote {}.", out.display());
        }
        "import" => {
            let (lines, whole) = import::import(
                &a.file(0, "<file>")?,
                a.get("map"),
                &a.out()?,
                a.has("force"),
            )?;
            println!("{}", lines.join("\n"));
            return Ok(ExitCode::from(u8::from(!whole)));
        }
        "play" => {
            let level = a.level()?;
            if let Some(to) = a.get("to") {
                let runs = play::play_to(&level, to, a.get("from"), !a.has("walk"), false)?;
                if let Some(out) = a.get("out") {
                    write(
                        Path::new(out),
                        &play::trail_png(&level, &runs.trails, None)?,
                    )?;
                }
                println!("{}", serde_json::to_string_pretty(&runs.text)?);
                return Ok(ExitCode::from(u8::from(!runs.whole)));
            }
            let route =
                match a.get("route") {
                    Some(p) => {
                        let text = std::fs::read_to_string(p).with_context(|| p.to_string())?;
                        Some(serde_json::from_str::<Vec<[f32; 3]>>(&text).context(
                            "the route file should be a list of points: [[x, y, z], ...]",
                        )?)
                    }
                    None => None,
                };
            let run = play::play(&level, route, a.get("from"), !a.has("walk"))?;
            if let Some(out) = a.get("out") {
                let png = play::trail_png(&level, std::slice::from_ref(&run.result.trail), None)?;
                write(Path::new(out), &png)?;
            }
            println!("{}", play::summary(&run));
            if !run.result.complete {
                return Ok(ExitCode::from(1));
            }
        }
        "export" => println!("{}", ops::export(&a.file(0, "<file>")?, &a.out()?)?),
        "format" => {
            let names = a.pos.join(",");
            print!("{}", ops::format_help(&names)?);
        }
        "schema" => println!("{}", ops::schema()),
        "mcp" => mcp::serve()?,
        other => bail!("unknown command {other:?}\n\n{USAGE}"),
    }
    Ok(ExitCode::SUCCESS)
}

fn render_args(a: &Args) -> Result<ops::RenderArgs> {
    let mut r = ops::RenderArgs::default();
    if let Some(v) = a.get("view") {
        r.view = v.to_string();
    }
    if let Some(s) = a.get("size") {
        let (w, h) = s
            .split_once('x')
            .with_context(|| format!("--size wants <width>x<height>, not {s:?}"))?;
        r.width = w.parse()?;
        r.height = h.parse()?;
    }
    if let Some(c) = a.get("cut") {
        r.cut = Some(c.parse().context("--cut wants a height in metres")?);
    }
    r.floor = a.get("floor").map(str::to_string);
    r.light = a.has("light");
    r.labels = !a.has("no-labels");
    r.checks = !a.has("no-checks");
    r.blockers = !a.has("no-blockers");
    if let Some(h) = a.get("highlight") {
        r.highlight = h.split(',').map(|s| s.trim().to_string()).collect();
    }
    Ok(r)
}

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, bytes).with_context(|| format!("{}", path.display()))
}

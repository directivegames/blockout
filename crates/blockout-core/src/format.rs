//! The level format in words: every piece, group and command with its fields,
//! made from the same types that read it, so it is never out of date. Much
//! shorter than the JSON Schema.

use anyhow::{Result, bail};
use serde_json::Value;

/// One thing to look up: a piece, a group, a command or a table.
struct Entry {
    name: String,
    /// What it is one of.
    of: &'static str,
    text: String,
}

/// The format of everything, or only of `names`: kinds of pieces and groups,
/// commands, or `player`, `material`, `skin`, `level`, `floor`.
pub fn format_help(names: &[&str]) -> Result<String> {
    let all = entries();
    let mut out = String::new();
    if names.is_empty() {
        out += "Fields are `name = default: what it is`; those without a default must be given. \
                Metres and degrees.\n";
        let mut of = "";
        for e in &all {
            if e.of != of {
                of = e.of;
                out += &format!("\n# {of}\n");
            }
            out += &format!("\n{}", e.text);
        }
        return Ok(out);
    }
    for name in names {
        // What holds others is answered with the names of those.
        let of = match *name {
            "piece" | "pieces" => "Pieces",
            "group" | "groups" => "Groups",
            "command" | "commands" => "Commands",
            _ => "-",
        };
        let kinds: Vec<&Entry> = all.iter().filter(|e| e.of.starts_with(of)).collect();
        if let Some(first) = kinds.first() {
            let kinds: Vec<&str> = kinds.iter().map(|e| e.name.as_str()).collect();
            out += &format!(
                "{}: {}. Look one up by its name.\n\n",
                first.of,
                kinds.join(", ")
            );
            continue;
        }
        let found: Vec<&Entry> = all.iter().filter(|e| e.name == *name).collect();
        if found.is_empty() {
            let known: Vec<&str> = all.iter().map(|e| e.name.as_str()).collect();
            bail!(
                "no piece, group or command is called {name:?}: there are {}",
                known.join(", ")
            );
        }
        for e in found {
            out += &format!("{}\n", e.text);
        }
    }
    Ok(out)
}

fn entries() -> Vec<Entry> {
    let schema = crate::schema();
    let level = &schema["level"];
    let commands = &schema["commands"];
    let mut out = Vec::new();
    let mut several = |of: &'static str, root: &Value, def: &str, tag: &str| {
        for v in root["$defs"][def]["oneOf"].as_array().into_iter().flatten() {
            let name = v["properties"][tag]["const"].as_str().unwrap_or_default();
            out.push(Entry {
                name: name.into(),
                of,
                text: entry(root, name, tag, v),
            });
        }
    };
    several("Pieces, by kind", level, "Piece", "kind");
    several(
        "Groups, by kind (for the build command)",
        commands,
        "Group",
        "kind",
    );
    several("Commands, by op", commands, "Command", "op");
    for (name, def) in [
        ("level", level),
        ("player", &level["$defs"]["Player"]),
        ("floor", &level["$defs"]["Floor"]),
        ("material", &level["$defs"]["Material"]),
        ("skin", &level["$defs"]["Skin"]),
        ("portal", &commands["$defs"]["Portal"]),
    ] {
        out.push(Entry {
            name: name.into(),
            of: "Tables",
            text: entry(
                if name == "portal" { commands } else { level },
                name,
                "",
                def,
            ),
        });
    }
    out.push(Entry {
        name: "role".into(),
        of: "Tables",
        text: format!(
            "role: what a shape is for.\n{}",
            choices(&level["$defs"]["Role"])
        ),
    });
    out
}

/// One line, however it was written.
fn plain(v: &Value) -> String {
    let text = v["description"].as_str().unwrap_or_default();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn entry(root: &Value, name: &str, tag: &str, v: &Value) -> String {
    let mut out = format!("{name}: {}\n", plain(v));
    let required = v["required"].as_array();
    let must = |k: &str| required.is_some_and(|r| r.iter().any(|n| n == k));
    for (k, f) in v["properties"].as_object().into_iter().flatten() {
        if k == tag {
            continue;
        }
        out += &format!("  {k}");
        match &f["default"] {
            Value::Null if must(k) => out += " (must be given)",
            Value::Null => {}
            d => {
                let d = short(d);
                // The points of a brush say little.
                out += &format!(" = {}", if d.len() > 60 { "[...]" } else { &d });
            }
        }
        let what = [kind(root, f), plain(f)];
        let what: Vec<&str> = what
            .iter()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .collect();
        if !what.is_empty() {
            out += &format!(": {}", what.join(". "));
        }
        out += "\n";
    }
    out
}

/// A default, with numbers as people write them.
fn short(v: &Value) -> String {
    match v {
        Value::Number(n) => format!("{}", n.as_f64().unwrap_or_default() as f32),
        Value::Array(a) => format!("[{}]", a.iter().map(short).collect::<Vec<_>>().join(", ")),
        Value::Object(_) => "{...}".into(),
        v => v.to_string(),
    }
}

/// What a field takes, where its name and default do not show it.
fn kind(root: &Value, f: &Value) -> String {
    let link = |f: &Value| {
        let r = f["$ref"].as_str()?;
        Some(r.trim_start_matches("#/$defs/").to_string())
    };
    let options = f["anyOf"].as_array().into_iter().flatten().find_map(link);
    if let Some(def) = link(f).or(options) {
        return match names(&root["$defs"][&def]) {
            names if names.is_empty() => format!("see {}", def.to_lowercase()),
            names => names.join(", "),
        };
    }
    if f["type"] == "array" {
        let item = &f["items"];
        return match (link(item), item["type"].as_str()) {
            (Some(def), _) => format!("list of {}", def.to_lowercase()),
            (_, Some("array")) => "list of [x, y, z]".into(),
            (_, Some("string")) => "list of names".into(),
            _ => String::new(),
        };
    }
    String::new()
}

/// The words an enum takes.
fn names(def: &Value) -> Vec<String> {
    let word = |v: &Value| v.as_str().map(String::from);
    if let Some(all) = def["enum"].as_array() {
        return all.iter().filter_map(word).collect();
    }
    let all = def["oneOf"].as_array().into_iter().flatten();
    all.flat_map(|v| match v["enum"].as_array() {
        Some(e) => e.iter().filter_map(word).collect(),
        None => word(&v["const"]).into_iter().collect::<Vec<_>>(),
    })
    .collect()
}

/// The words an enum takes, with what each means.
fn choices(def: &Value) -> String {
    let all = def["oneOf"].as_array().into_iter().flatten();
    all.map(|v| {
        let words = match v["enum"].as_array() {
            Some(e) => e
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", "),
            None => v["const"].as_str().unwrap_or_default().to_string(),
        };
        match plain(v) {
            d if d.is_empty() => format!("  {words}\n"),
            d => format!("  {words}: {d}\n"),
        }
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_format_is_short_and_has_every_kind_and_command() {
        let all = format_help(&[]).unwrap();
        if std::env::var_os("SHOW_FORMAT").is_some() {
            println!("{all}");
        }
        assert!(all.len() < 24_000, "{} letters", all.len());
        for name in [
            "room",
            "teleporter",
            "stairway",
            "set_floor",
            "clear",
            "player",
        ] {
            assert!(all.contains(&format!("\n{name}: ")), "{name} is missing");
        }
        assert!(all.contains("w = 8"), "{all}");
    }

    #[test]
    fn one_kind_can_be_looked_up_and_a_wrong_name_lists_them() {
        let stairs = format_help(&["stairs"]).unwrap();
        assert!(stairs.starts_with("stairs: "), "{stairs}");
        assert!(stairs.contains("north, south, east, west"), "{stairs}");
        assert!(stairs.len() < 1500);
        let e = format_help(&["stair"]).unwrap_err().to_string();
        assert!(e.contains("stairs") && e.contains("railing"), "{e}");
    }
}

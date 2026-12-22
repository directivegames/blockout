//! The one list of edits. The app's buttons, undo, the command line and the
//! MCP server all change a level through [`apply`], so they cannot drift
//! apart. Commands are JSON: `{"op": "add", "piece": {...}}`.

use anyhow::{Context as _, Result, anyhow, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::floor::{Floor, Floors, LEAST_APART, round};
use crate::group::Group;
use crate::join::join;
use crate::level::{Level, Piece, Player, Preset};
use crate::material::Material;
use crate::shape::move_corners;
use crate::transform::{goes_with_room, rotate, scale};

/// One edit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Add a piece. A missing name is made from its kind (`room_1`).
    /// With `in`, the name of a room, its place is counted from the middle of
    /// that room's floor: `x` 2 is 2 m east of it, and `y` 0 on the floor.
    Add {
        piece: Piece,
        #[serde(default, rename = "in", skip_serializing_if = "Option::is_none")]
        inside: Option<String>,
    },
    /// Add a ready-made group of pieces: a stairway with its hole and rails, a
    /// railing, a torch with its lamp, two portals, or a room beside another
    /// one with a door between them. `in` works as for `add`.
    Build {
        group: Group,
        #[serde(default, rename = "in", skip_serializing_if = "Option::is_none")]
        inside: Option<String>,
    },
    /// Delete every piece, floor and material. The title and the player's
    /// sizes stay. With `add` commands after it, a whole level is replaced
    /// in one step, or left as it was when one of them fails.
    Clear,
    /// Change some fields of a piece, such as `{"w": 10, "role": "cover"}`.
    /// The kind and name stay (use `rename`).
    Set {
        name: String,
        fields: Map<String, Value>,
    },
    /// Move pieces by `[x, y, z]` metres. An opening slides along its wall.
    /// One in a room that moves too goes with the room.
    Move { names: Vec<String>, by: [f32; 3] },
    /// Turn pieces by `degrees`, clockwise seen from above, about the point
    /// `[x, z]`, or without `about` about the middle of them all. Openings
    /// turn with their room. Brushes, curves, pillars, markers, lamps and
    /// notes turn by any angle, everything else by 90, 180 or 270.
    Rotate {
        names: Vec<String>,
        degrees: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        about: Option<[f32; 2]>,
    },
    /// Make pieces larger or smaller by `[x, y, z]`: `[2, 1, 1]` is twice as
    /// wide. They grow from the point `about`, or without it from the middle
    /// of their bottom. The doors of a room keep their size.
    Scale {
        names: Vec<String>,
        by: [f32; 3],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        about: Option<[f32; 3]>,
    },
    /// Move corners of a piece by `[x, y, z]` metres. `corners` are the
    /// places in the level of those to move. A block or ramp that is no
    /// longer one becomes a brush with the same name. A room, and any other
    /// box, stays a box: its walls go along with their corners.
    MoveCorners {
        name: String,
        corners: Vec<[f32; 3]>,
        by: [f32; 3],
    },
    /// Make one space of rooms that touch: the wall between them opens from
    /// end to end and from floor to top. Doors in that part of the wall go.
    /// To close it again, delete the new opening.
    Join { names: Vec<String> },
    /// Delete pieces. Deleting a room deletes its openings.
    Delete { names: Vec<String> },
    /// Rename a piece. Openings follow a renamed room.
    Rename { name: String, to: String },
    /// Copy pieces, moved by `[x, y, z]`. Copying a room copies its openings.
    Duplicate { names: Vec<String>, by: [f32; 3] },
    /// Change the player's sizes: a preset, then any fields given.
    Player {
        #[serde(default)]
        preset: Option<Preset>,
        #[serde(default)]
        fields: Map<String, Value>,
    },
    /// Change the level's title or grid step.
    Level {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        grid: Option<f32>,
    },
    /// Add a floor (a storey). Without `y` it goes on top of the highest
    /// one; without a name it gets one, such as `Upper`.
    AddFloor {
        #[serde(default)]
        name: String,
        #[serde(default)]
        y: Option<f32>,
    },
    /// Rename a floor (`to`), or change its height (`y`). Its pieces move up
    /// or down with it.
    SetFloor {
        name: String,
        #[serde(default)]
        to: Option<String>,
        #[serde(default)]
        y: Option<f32>,
    },
    /// Take a floor off the list. Its pieces stay where they are.
    RemoveFloor { name: String },
    /// Add a material, or replace the one of that name. Put it on a piece
    /// with `set`: `{"skins": [{"material": "brick"}]}`, or on a curve with
    /// `{"material": "brick"}`.
    SetMaterial { material: Material },
    /// Delete a material, and take it off every piece.
    RemoveMaterial { name: String },
}

/// What a command changed, by piece name. Floors are not pieces, so adding
/// one is not in here.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Applied {
    pub created: Vec<String>,
    pub changed: Vec<String>,
    pub deleted: Vec<String>,
}

impl Applied {
    pub fn merge(&mut self, other: Applied) {
        self.created.extend(other.created);
        self.changed.extend(other.changed);
        self.deleted.extend(other.deleted);
    }
}

impl Command {
    /// A short description for the undo list.
    pub fn label(&self) -> String {
        match self {
            Command::Add { piece, .. } => format!("Add {}", piece.kind()),
            Command::Build { group, .. } => format!("Add {}", group.kind()),
            Command::Clear => "Delete everything".into(),
            Command::Set { name, .. } => format!("Change {name}"),
            Command::Move { names, .. } => format!("Move {}", list(names)),
            Command::Rotate { names, .. } => format!("Rotate {}", list(names)),
            Command::Scale { names, .. } => format!("Scale {}", list(names)),
            Command::MoveCorners { name, .. } => format!("Move corners of {name}"),
            Command::Join { names } => format!("Join {}", list(names)),
            Command::Delete { names } => format!("Delete {}", list(names)),
            Command::Rename { name, to } => format!("Rename {name} to {to}"),
            Command::Duplicate { names, .. } => format!("Duplicate {}", list(names)),
            Command::Player { .. } => "Change player sizes".into(),
            Command::Level { .. } => "Change level".into(),
            Command::AddFloor { .. } => "Add floor".into(),
            Command::SetFloor { name, .. } => format!("Change floor {name}"),
            Command::RemoveFloor { name } => format!("Remove floor {name}"),
            Command::SetMaterial { material } => format!("Change material {}", material.name),
            Command::RemoveMaterial { name } => format!("Remove material {name}"),
        }
    }
}

/// The middle of the floor of a room.
fn middle(level: &Level, room: &str) -> Result<[f32; 3]> {
    let Some(r) = level.room(room) else {
        bail!("in: no room is named {room:?}");
    };
    Ok([r.x, r.y, r.z])
}

fn list(names: &[String]) -> String {
    match names {
        [one] => one.clone(),
        _ => format!("{} pieces", names.len()),
    }
}

/// Applies `command` to `level`. On an error the level is left as it was.
pub fn apply(level: &mut Level, command: &Command) -> Result<Applied> {
    let mut next = level.clone();
    let applied = apply_inner(&mut next, command)?;
    next.validate()?;
    *level = next;
    Ok(applied)
}

/// Applies a list of commands as one change: all of them or none. On an
/// error it says every command that failed, not only the first.
pub fn apply_all(level: &mut Level, commands: &[Command]) -> Result<Applied> {
    let mut next = level.clone();
    let mut applied = Applied::default();
    let mut wrong = Vec::new();
    for (i, c) in commands.iter().enumerate() {
        match apply_inner(&mut next, c) {
            Ok(a) => applied.merge(a),
            Err(e) => wrong.push(format!("command {} ({}): {e:#}", i + 1, c.label())),
        }
    }
    all_right(wrong)?;
    if let Err(e) = next.validate() {
        return Err(match blame(level, commands, &format!("{e:#}")) {
            Some(i) => e.context(format!("command {} ({})", i + 1, commands[i].label())),
            None => e,
        });
    }
    *level = next;
    Ok(applied)
}

/// The command after which the level had the fault that it ended with.
fn blame(level: &Level, commands: &[Command], fault: &str) -> Option<usize> {
    let mut next = level.clone();
    let mut from = None;
    for (i, c) in commands.iter().enumerate() {
        apply_inner(&mut next, c).ok()?;
        let same = next.validate().is_err_and(|e| format!("{e:#}") == fault);
        from = if same { from.or(Some(i)) } else { None };
    }
    from
}

/// The most errors that are listed for one list of commands.
const MOST_ERRORS: usize = 12;

/// An error with everything in `wrong`, if there is anything.
fn all_right(mut wrong: Vec<String>) -> Result<()> {
    let count = wrong.len();
    if count == 0 {
        return Ok(());
    }
    wrong.truncate(MOST_ERRORS);
    let mut text = wrong.join("\n");
    if count > MOST_ERRORS {
        text += &format!("\nand {} more", count - MOST_ERRORS);
    }
    if count > 1 {
        text = format!("{count} commands failed, so nothing was changed:\n{text}");
    }
    bail!(text)
}

/// Says what does take a material, when `kind` was given one and does not.
fn about_materials(kind: &str, error: &str) -> &'static str {
    let asked =
        error.contains("unknown field `skins`") || error.contains("unknown field `material`");
    match kind {
        _ if !asked => "",
        "block" | "ramp" | "brush" => ": materials go in skins, as [{\"material\": \"brick\"}]",
        "curve" => ": a curve has one material, as \"material\": \"brick\"",
        _ => {
            ": only blocks, ramps and brushes (skins) and curves (material) take materials. \
             Put thin blocks where they should show"
        }
    }
}

/// Reads commands from JSON: one command, or a list of them.
pub fn parse(text: &str) -> Result<Vec<Command>> {
    let value: Value = serde_json::from_str(text).context("not JSON")?;
    let items = match value {
        Value::Array(items) => items,
        v => vec![v],
    };
    let mut commands = Vec::with_capacity(items.len());
    let mut wrong = Vec::new();
    for (i, v) in items.into_iter().enumerate() {
        let kind = v["piece"]["kind"].as_str().unwrap_or("").to_string();
        match serde_json::from_value(v) {
            Ok(c) => commands.push(c),
            Err(e) => {
                let e = e.to_string();
                let more = about_materials(&kind, &e);
                wrong.push(format!("command {}: {e}{more}", i + 1));
            }
        }
    }
    all_right(wrong)?;
    Ok(commands)
}

fn index(level: &Level, name: &str) -> Result<usize> {
    level
        .find(name)
        .with_context(|| format!("no piece is named {name:?}"))
}

/// The floors, and the place of the one called `name` among them.
fn floor_index(level: &Level, name: &str) -> Result<(Floors, usize)> {
    let floors = Floors::of(level);
    let i = floors.find(name).with_context(|| {
        let names: Vec<&str> = floors.list().iter().map(|f| f.name.as_str()).collect();
        format!(
            "no floor is named {name:?}: the level has {}",
            names.join(", ")
        )
    })?;
    Ok((floors, i))
}

fn apply_inner(level: &mut Level, command: &Command) -> Result<Applied> {
    let mut out = Applied::default();
    match command {
        Command::Add { piece, inside } => {
            let mut piece = piece.clone();
            if let Some(name) = inside {
                let by = middle(level, name)?;
                match &mut piece {
                    Piece::Opening(o) if o.room.is_empty() => o.room = name.clone(),
                    Piece::Opening(_) => {}
                    p => p.translate(by),
                }
            }
            if piece.name().is_empty() {
                let base = match &piece {
                    Piece::Opening(o) => format!("{}_{}_door", o.room, o.side.name()),
                    p => format!("{}_1", p.kind()),
                };
                *piece.name_mut() = level.unique_name(&base);
            } else if level.find(piece.name()).is_some() {
                bail!("a piece is already named {:?}", piece.name());
            }
            if let Piece::Opening(o) = &piece
                && level.room(&o.room).is_none()
            {
                bail!("opening {:?}: no room is named {:?}", o.name, o.room);
            }
            out.created.push(piece.name().to_string());
            level.pieces.push(piece);
        }
        Command::Build { group, inside } => {
            let mut group = group.clone();
            if let Some(name) = inside {
                group.put_in(name, middle(level, name)?);
            }
            for piece in group.pieces(level)? {
                let inside = None;
                out.merge(apply_inner(level, &Command::Add { piece, inside })?);
            }
        }
        Command::Clear => {
            out.deleted = level.pieces.iter().map(|p| p.name().to_string()).collect();
            level.pieces.clear();
            level.floors.clear();
            level.materials.clear();
        }
        Command::Set { name, fields } => {
            let i = index(level, name)?;
            let mut value = serde_json::to_value(&level.pieces[i])?;
            let obj = value.as_object_mut().expect("pieces are objects");
            for (k, v) in fields {
                if k == "kind" || k == "name" {
                    bail!("{name}: {k} cannot be set (use rename, or delete and add)");
                }
                obj.insert(k.clone(), v.clone());
            }
            let kind = level.pieces[i].kind();
            let piece: Piece = serde_json::from_value(value).map_err(|e| {
                let e = e.to_string();
                let more = about_materials(kind, &e);
                anyhow!("setting {name}: {e}{more}")
            })?;
            if let Piece::Opening(o) = &piece
                && level.room(&o.room).is_none()
            {
                bail!("opening {:?}: no room is named {:?}", o.name, o.room);
            }
            level.pieces[i] = piece;
            out.changed.push(name.clone());
        }
        Command::Move { names, by } => {
            for name in names {
                let i = index(level, name)?;
                if !goes_with_room(level, name, names) {
                    level.pieces[i].translate(*by);
                }
                out.changed.push(name.clone());
            }
        }
        Command::Rotate {
            names,
            degrees,
            about,
        } => {
            for name in names {
                index(level, name)?;
            }
            rotate(level, names, *degrees, *about)?;
            out.changed.extend(names.iter().cloned());
        }
        Command::Scale { names, by, about } => {
            for name in names {
                index(level, name)?;
            }
            scale(level, names, *by, *about)?;
            out.changed.extend(names.iter().cloned());
        }
        Command::MoveCorners { name, corners, by } => {
            let i = index(level, name)?;
            move_corners(level, i, corners, *by)?;
            out.changed.push(name.clone());
        }
        Command::Join { names } => {
            for name in names {
                index(level, name)?;
            }
            let joined = join(level, names)?;
            out.created.extend(joined.created);
            out.deleted.extend(joined.deleted);
        }
        Command::Delete { names } => {
            for name in names {
                index(level, name)?;
            }
            let mut gone: Vec<String> = names.clone();
            for p in &level.pieces {
                if let Piece::Opening(o) = p
                    && names.contains(&o.room)
                    && !gone.contains(&o.name)
                {
                    gone.push(o.name.clone());
                }
            }
            level.pieces.retain(|p| !gone.iter().any(|g| g == p.name()));
            out.deleted = gone;
        }
        Command::Rename { name, to } => {
            if to.is_empty() {
                bail!("a name cannot be empty");
            }
            if name == to {
                return Ok(out);
            }
            if level.find(to).is_some() {
                bail!("a piece is already named {to:?}");
            }
            let i = index(level, name)?;
            *level.pieces[i].name_mut() = to.clone();
            for p in &mut level.pieces {
                if let Piece::Opening(o) = p
                    && o.room == *name
                {
                    o.room = to.clone();
                }
            }
            out.deleted.push(name.clone());
            out.created.push(to.clone());
        }
        Command::Duplicate { names, by } => {
            for name in names {
                let i = index(level, name)?;
                if goes_with_room(level, name, names) {
                    continue;
                }
                let mut copy = level.pieces[i].clone();
                let new_name = level.unique_name(name);
                *copy.name_mut() = new_name.clone();
                // An opening copied on its own moves with `by` like any piece;
                // one copied with its room stays where it is on the new room.
                copy.translate(*by);
                level.pieces.push(copy);
                out.created.push(new_name.clone());
                if matches!(level.pieces[i], Piece::Room(_)) {
                    let openings: Vec<Piece> = level
                        .pieces
                        .iter()
                        .filter(|p| matches!(p, Piece::Opening(o) if o.room == *name))
                        .cloned()
                        .collect();
                    for mut o in openings {
                        let n = level.unique_name(o.name());
                        if let Piece::Opening(op) = &mut o {
                            op.name = n.clone();
                            op.room = new_name.clone();
                        }
                        level.pieces.push(o);
                        out.created.push(n);
                    }
                }
            }
        }
        Command::Player { preset, fields } => {
            if let Some(p) = preset {
                level.player = Player::preset(*p);
            }
            if !fields.is_empty() {
                let mut value = serde_json::to_value(level.player)?;
                let obj = value.as_object_mut().expect("player is an object");
                for (k, v) in fields {
                    obj.insert(k.clone(), v.clone());
                }
                level.player = serde_json::from_value(value).context("player")?;
            }
        }
        Command::Level { name, grid } => {
            if let Some(n) = name {
                level.name = n.clone();
            }
            if let Some(g) = grid {
                level.grid = *g;
            }
        }
        // These write down the floors found from the rooms first, so the
        // others stay as they are.
        Command::AddFloor { name, y } => {
            let floors = Floors::of(level);
            let y = round(y.unwrap_or_else(|| floors.next_up(level)));
            let name = if name.is_empty() {
                floors.new_name(y)
            } else {
                name.clone()
            };
            let near = |f: &&Floor| (f.y - y).abs() < LEAST_APART;
            if let Some(f) = floors.list().iter().find(near) {
                bail!(
                    "floor {:?} is there already, at {} m (a level always has one): to name it \
                     {name:?}, use set_floor with name {:?} and to {name:?}",
                    f.name,
                    f.y,
                    f.name
                );
            }
            level.floors = floors.list().to_vec();
            level.floors.push(Floor { name, y });
            level.floors.sort_by(|a, b| a.y.total_cmp(&b.y));
        }
        Command::SetFloor { name, to, y } => {
            let (floors, i) = floor_index(level, name)?;
            level.floors = floors.list().to_vec();
            if let Some(to) = to {
                level.floors[i].name = to.clone();
            }
            if let Some(y) = y {
                let y = round(*y);
                let by = y - level.floors[i].y;
                level.floors[i].y = y;
                let on_it: Vec<bool> = level
                    .pieces
                    .iter()
                    .map(|p| floors.of_piece(level, p) == i)
                    .collect();
                for (p, on_it) in level.pieces.iter_mut().zip(on_it) {
                    // Openings go with their room.
                    if on_it && by != 0.0 && p.position().is_some() {
                        p.translate([0.0, by, 0.0]);
                        p.round_height();
                        out.changed.push(p.name().to_string());
                    }
                }
                // So do the ways out of teleporters, which are places too.
                for p in &mut level.pieces {
                    if let Piece::Teleporter(t) = p
                        && by != 0.0
                        && floors.at(t.to_y) == i
                    {
                        t.to_y = round(t.to_y + by);
                        out.changed.push(t.name.clone());
                    }
                }
                level.floors.sort_by(|a, b| a.y.total_cmp(&b.y));
            }
        }
        Command::RemoveFloor { name } => {
            let (floors, i) = floor_index(level, name)?;
            level.floors = floors.list().to_vec();
            if level.floors.len() == 1 {
                bail!("{name} is the only floor: a level has at least one");
            }
            level.floors.remove(i);
        }
        Command::SetMaterial { material } => {
            let same = |m: &&mut Material| m.name == material.name;
            match level.materials.iter_mut().find(same) {
                Some(m) => *m = material.clone(),
                None => level.materials.push(material.clone()),
            }
        }
        Command::RemoveMaterial { name } => {
            let had = level.materials.len();
            level.materials.retain(|m| m.name != *name);
            if level.materials.len() == had {
                bail!("no material is named {name:?}");
            }
            for p in &mut level.pieces {
                if p.strip(name) {
                    out.changed.push(p.name().to_string());
                }
            }
        }
    }
    Ok(out)
}

/// A level with its undo history.
#[derive(Debug, Clone)]
pub struct History {
    undo: Vec<(String, Level)>,
    redo: Vec<(String, Level)>,
    /// The most undo steps kept.
    pub limit: usize,
}

impl Default for History {
    fn default() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            limit: 200,
        }
    }
}

impl History {
    /// Applies `commands` to `level` as one undo step labelled `label`.
    pub fn apply(
        &mut self,
        level: &mut Level,
        label: &str,
        commands: &[Command],
    ) -> Result<Applied> {
        let before = level.clone();
        let applied = apply_all(level, commands)?;
        if *level != before {
            self.push(label, before);
        }
        Ok(applied)
    }

    /// Records `before` as the state to go back to, for a change made some
    /// other way (such as the file changing on disk).
    pub fn push(&mut self, label: &str, before: Level) {
        self.undo.push((label.to_string(), before));
        if self.undo.len() > self.limit {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The label of the step undo would take back.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|(l, _)| l.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|(l, _)| l.as_str())
    }

    pub fn undo(&mut self, level: &mut Level) -> Option<String> {
        let (label, before) = self.undo.pop()?;
        self.redo
            .push((label.clone(), std::mem::replace(level, before)));
        Some(label)
    }

    pub fn redo(&mut self, level: &mut Level) -> Option<String> {
        let (label, after) = self.redo.pop()?;
        self.undo
            .push((label.clone(), std::mem::replace(level, after)));
        Some(label)
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::{Dir, Opening, Room};

    fn level() -> Level {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(Piece::Room(Room {
            name: "hall".into(),
            ..Room::default()
        }));
        l.pieces.push(Piece::Opening(Opening {
            name: "door".into(),
            room: "hall".into(),
            side: Dir::East,
            ..Opening::default()
        }));
        l
    }

    #[test]
    fn commands_read_from_json() {
        let cmds = parse(
            r#"[{"op":"add","piece":{"kind":"block","x":2}},
                {"op":"set","name":"hall","fields":{"w":12}},
                {"op":"move","names":["hall"],"by":[1,0,0]}]"#,
        )
        .unwrap();
        assert_eq!(cmds.len(), 3);
        let mut l = level();
        let applied = apply_all(&mut l, &cmds).unwrap();
        assert_eq!(applied.created, vec!["block_1"]);
        assert_eq!(l.room("hall").unwrap().w, 12.0);
        assert_eq!(l.room("hall").unwrap().x, 1.0);
    }

    #[test]
    fn a_failing_command_changes_nothing() {
        let mut l = level();
        let before = l.clone();
        let cmds = parse(
            r#"[{"op":"add","piece":{"kind":"block","name":"b"}},
                {"op":"set","name":"nope","fields":{"w":1}}]"#,
        )
        .unwrap();
        assert!(apply_all(&mut l, &cmds).is_err());
        assert_eq!(l, before);
    }

    #[test]
    fn setting_a_misspelt_field_is_an_error() {
        let mut l = level();
        let c = parse(r#"{"op":"set","name":"hall","fields":{"widht":3}}"#).unwrap();
        assert!(apply(&mut l, &c[0]).is_err());
    }

    #[test]
    fn deleting_a_room_deletes_its_openings() {
        let mut l = level();
        let a = apply(
            &mut l,
            &Command::Delete {
                names: vec!["hall".into()],
            },
        )
        .unwrap();
        assert!(l.pieces.is_empty());
        assert_eq!(a.deleted.len(), 2);
    }

    #[test]
    fn renaming_a_room_keeps_its_openings() {
        let mut l = level();
        apply(
            &mut l,
            &Command::Rename {
                name: "hall".into(),
                to: "lobby".into(),
            },
        )
        .unwrap();
        let Piece::Opening(o) = l.get("door").unwrap() else {
            panic!()
        };
        assert_eq!(o.room, "lobby");
    }

    #[test]
    fn duplicating_a_room_copies_its_openings() {
        let mut l = level();
        let a = apply(
            &mut l,
            &Command::Duplicate {
                names: vec!["hall".into()],
                by: [10.0, 0.0, 0.0],
            },
        )
        .unwrap();
        assert_eq!(a.created, vec!["hall_2", "door_2"]);
        let Piece::Opening(o) = l.get("door_2").unwrap() else {
            panic!()
        };
        assert_eq!(o.room, "hall_2");
    }

    #[test]
    fn undo_and_redo_step_through_changes() {
        let mut l = level();
        let mut h = History::default();
        let original = l.clone();
        h.apply(
            &mut l,
            "move",
            &[Command::Move {
                names: vec!["hall".into()],
                by: [1.0, 0.0, 0.0],
            }],
        )
        .unwrap();
        let moved = l.clone();
        assert_eq!(h.undo(&mut l).as_deref(), Some("move"));
        assert_eq!(l, original);
        h.redo(&mut l);
        assert_eq!(l, moved);
    }

    #[test]
    fn a_failed_list_says_every_command_that_is_wrong() {
        let text = r#"[{"op":"add","piece":{"kind":"room","heigth":3}},
            {"op":"add","piece":{"kind":"room"}},
            {"op":"add","piece":{"kind":"room","skins":[]}}]"#;
        let e = parse(text).unwrap_err().to_string();
        assert!(e.contains("command 1") && e.contains("heigth"), "{e}");
        assert!(e.contains("command 3") && e.contains("only blocks"), "{e}");
        assert!(!e.contains("command 2:"), "{e}");
        let mut level = Level::new("t", Preset::Fps);
        let text = r#"[{"op":"delete","names":["a"]},{"op":"add","piece":{"kind":"room"}},
            {"op":"delete","names":["b"]}]"#;
        let e = apply_all(&mut level, &parse(text).unwrap()).unwrap_err();
        let e = e.to_string();
        assert!(e.contains("command 1") && e.contains("command 3"), "{e}");
        assert!(level.pieces.is_empty());
    }

    #[test]
    fn a_fault_found_at_the_end_names_the_command_that_made_it() {
        let mut level = Level::new("t", Preset::Fps);
        let text = r#"[{"op":"add","piece":{"kind":"room","name":"a"}},
            {"op":"add","piece":{"kind":"room","name":"b","w":-1}},
            {"op":"add","piece":{"kind":"room","name":"c"}}]"#;
        let e = apply_all(&mut level, &parse(text).unwrap()).unwrap_err();
        let e = format!("{e:#}");
        assert!(e.contains("command 2") && e.contains("b: w"), "{e}");
        let text = r#"[{"op":"add_floor","name":"Low","y":0.2}]"#;
        let e = apply_all(&mut level, &parse(text).unwrap()).unwrap_err();
        let e = format!("{e:#}");
        assert!(e.contains("command 1") && e.contains("Ground"), "{e}");
    }

    #[test]
    fn clear_and_add_replace_a_level_in_one_step_or_not_at_all() {
        let mut level = Level::new("t", Preset::Fps);
        let add = |n: &str| format!(r#"{{"op":"add","piece":{{"kind":"room","name":"{n}"}}}}"#);
        apply_all(&mut level, &parse(&add("old")).unwrap()).unwrap();
        let bad = format!(
            r#"[{{"op":"clear"}},{},{{"op":"delete","names":["x"]}}]"#,
            add("new")
        );
        assert!(apply_all(&mut level, &parse(&bad).unwrap()).is_err());
        assert!(level.get("old").is_some(), "left as it was");
        let good = format!(r#"[{{"op":"clear"}},{}]"#, add("new"));
        apply_all(&mut level, &parse(&good).unwrap()).unwrap();
        assert!(level.get("old").is_none() && level.get("new").is_some());
    }
}

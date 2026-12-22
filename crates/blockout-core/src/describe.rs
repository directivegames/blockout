//! A short text summary of a level, for people and AI agents: rooms with
//! their sizes, what connects to what, the other pieces and the markers.

use std::fmt::Write as _;

use glam::Vec3;

use crate::check::Report;
use crate::floor::Floors;
use crate::geom::{piece_bounds, ride};
use crate::level::{Dir, Level, Opening, Piece, Room};

/// At most this many of the pieces that are not rooms or markers are listed.
const MOST_LISTED: usize = 80;

/// The pieces named, and those within `radius` of a point, nearest first, each
/// as a line of JSON with the fields that a command can set. The openings of
/// a room named come along.
pub fn pieces(level: &Level, names: &[&str], near: Option<(Vec3, f32)>) -> Vec<String> {
    let mut found: Vec<(f32, &Piece)> = Vec::new();
    for p in &level.pieces {
        let of = match p {
            Piece::Opening(o) => o.room.as_str(),
            _ => "",
        };
        if names.contains(&p.name()) || names.contains(&of) {
            found.push((-1.0, p));
        } else if let Some((at, radius)) = near
            && let Some(b) = piece_bounds(level, p)
        {
            let far = at.clamp(b.min, b.max).distance(at);
            if far <= radius {
                found.push((far, p));
            }
        }
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    let line = |(far, p): (f32, &Piece)| {
        let json = serde_json::to_string(p).unwrap_or_default();
        match far > 0.0 {
            true => format!("{far:.1} m away: {json}"),
            false => json,
        }
    };
    found.into_iter().map(line).collect()
}

/// The level in a few lines of plain text. With `report`, the check results
/// are added at the end.
pub fn describe(level: &Level, report: Option<&Report>) -> String {
    let mut s = String::new();
    let title = if level.name.is_empty() {
        "Untitled level"
    } else {
        &level.name
    };
    let p = &level.player;
    let _ = writeln!(s, "{title}");
    let _ = writeln!(
        s,
        "Player: {:.2} m tall, {:.2} m wide, walks {:.1} m/s, runs {:.1} m/s, jumps {:.2} m up and {:.1} m across, steps {:.2} m, slopes up to {:.0}°.",
        p.height,
        p.radius * 2.0,
        p.walk,
        p.run,
        p.jump,
        p.jump_distance(),
        p.step,
        p.slope
    );
    let _ = writeln!(s, "Grid: {} m. Axes: x east, y up, z south.", level.grid);

    let floors = Floors::of(level);
    if floors.list().len() > 1 {
        let _ = writeln!(s, "\nFloors, from the top:");
        for (i, f) in floors.list().iter().enumerate().rev() {
            let on_it: Vec<&Piece> = level
                .pieces
                .iter()
                .filter(|p| floors.of_piece(level, p) == i)
                .collect();
            let rooms: Vec<&str> = on_it
                .iter()
                .filter(|p| matches!(p, Piece::Room(_)))
                .map(|p| p.name())
                .collect();
            let rooms = if rooms.is_empty() {
                "no rooms".to_string()
            } else {
                format!("rooms {}", rooms.join(", "))
            };
            let ups: String = on_it
                .iter()
                .filter_map(|p| Some((p.name(), floors.way_up(p)?)))
                .map(|(name, to)| format!("; {name} up to {}", floors.list()[to].name))
                .collect();
            let _ = writeln!(
                s,
                "- {} at y {}: {} pieces, {rooms}{ups}",
                f.name,
                f.y,
                on_it.len()
            );
        }
    }

    let rooms: Vec<&Room> = level
        .pieces
        .iter()
        .filter_map(|p| match p {
            Piece::Room(r) => Some(r),
            _ => None,
        })
        .collect();
    if !rooms.is_empty() {
        let _ = writeln!(s, "\nRooms:");
        for r in &rooms {
            let mut extras = Vec::new();
            if !r.walls {
                extras.push("no walls");
            }
            if !r.floor {
                extras.push("no floor");
            }
            if r.ceiling {
                extras.push("ceiling");
            }
            let extras = if extras.is_empty() {
                String::new()
            } else {
                format!(", {}", extras.join(", "))
            };
            let walls = if r.walls {
                format!(", walls {} m high", r.h)
            } else {
                String::new()
            };
            let _ = writeln!(
                s,
                "- {}: {} x {} m, floor at y {}{walls}, centre ({}, {}){extras}",
                r.name, r.w, r.d, r.y, r.x, r.z
            );
            for p in &level.pieces {
                if let Piece::Opening(o) = p
                    && o.room == r.name
                {
                    let kind = if o.sill > p_step(level) {
                        "window"
                    } else {
                        "door"
                    };
                    let to = neighbour(&rooms, r, o)
                        .map(|n| format!(" to {n}"))
                        .unwrap_or_else(|| " to outside".into());
                    let _ = writeln!(
                        s,
                        "  - {kind} {} on the {} wall{to}: {} m wide, {} m high, offset {}{}",
                        o.name,
                        o.side.name(),
                        o.width,
                        o.height,
                        o.offset,
                        if o.sill > 0.0 {
                            format!(", sill {} m", o.sill)
                        } else {
                            String::new()
                        }
                    );
                }
            }
        }
    }

    let others: Vec<&Piece> = level
        .pieces
        .iter()
        .filter(|p| {
            matches!(
                p,
                Piece::Block(_)
                    | Piece::Ramp(_)
                    | Piece::Stairs(_)
                    | Piece::Pillar(_)
                    | Piece::Cut(_)
                    | Piece::Brush(_)
                    | Piece::Curve(_)
                    | Piece::Lift(_)
                    | Piece::JumpPad(_)
                    | Piece::Teleporter(_)
            )
        })
        .collect();
    if !others.is_empty() {
        let _ = writeln!(s, "\nOther pieces:");
        // What carries the player says the most, so it comes first.
        let mut others = others;
        others.sort_by_key(|p| ride(level, p).is_none());
        if others.len() > MOST_LISTED {
            let mut count: std::collections::BTreeMap<&str, usize> = Default::default();
            for p in &others[MOST_LISTED..] {
                *count.entry(p.kind()).or_default() += 1;
            }
            let left: Vec<String> = count.iter().map(|(k, n)| format!("{n} {k}")).collect();
            let _ = writeln!(
                s,
                "(the first {MOST_LISTED}; not listed: {})",
                left.join(", ")
            );
            others.truncate(MOST_LISTED);
        }
        for p in others {
            let line = match p {
                Piece::Block(b) => format!(
                    "- block {} ({}): {} x {} x {} m (w x h x d) at ({}, {}, {})",
                    b.name,
                    b.role.name(),
                    b.w,
                    b.h,
                    b.d,
                    b.x,
                    b.y,
                    b.z
                ),
                Piece::Ramp(b) => format!(
                    "- ramp {}: {} x {} m, rising {} m toward {}, at ({}, {}, {})",
                    b.name,
                    b.w,
                    b.d,
                    b.h,
                    b.up.name(),
                    b.x,
                    b.y,
                    b.z
                ),
                Piece::Stairs(b) => format!(
                    "- stairs {}: {} x {} m, climbing {} m toward {} in {} steps, at ({}, {}, {})",
                    b.name,
                    b.w,
                    b.d,
                    b.h,
                    b.up.name(),
                    b.step_count(),
                    b.x,
                    b.y,
                    b.z
                ),
                Piece::Pillar(b) => format!(
                    "- pillar {} ({}): radius {} m, {} m high, at ({}, {}, {})",
                    b.name,
                    b.role.name(),
                    b.radius,
                    b.h,
                    b.x,
                    b.y,
                    b.z
                ),
                Piece::Cut(b) => format!(
                    "- cut {}: {} x {} x {} m hole at ({}, {}, {})",
                    b.name, b.w, b.h, b.d, b.x, b.y, b.z
                ),
                Piece::Brush(b) => {
                    let Some(size) = piece_bounds(level, p).map(|b| b.size()) else {
                        continue;
                    };
                    format!(
                        "- brush {} ({}): {} corners, {:.2} x {:.2} x {:.2} m (w x h x d) at ({}, {}, {})",
                        b.name,
                        b.role.name(),
                        b.points.len(),
                        size.x,
                        size.y,
                        size.z,
                        b.x,
                        b.y,
                        b.z
                    )
                }
                Piece::Curve(b) => {
                    let Some(size) = piece_bounds(level, p).map(|b| b.size()) else {
                        continue;
                    };
                    format!(
                        "- curve {} ({}): {:.2} x {:.2} x {:.2} m (w x h x d) at ({}, {}, {})",
                        b.name,
                        b.role.name(),
                        size.x,
                        size.y,
                        size.z,
                        b.x,
                        b.y,
                        b.z
                    )
                }
                Piece::Lift(b) => format!(
                    "- lift {}: {} x {} m, from ({}, {}, {}) to ({}, {}, {}) in {} s, waiting {} s at each end",
                    b.name, b.w, b.d, b.x, b.y, b.z, b.to_x, b.to_y, b.to_z, b.seconds, b.wait
                ),
                Piece::JumpPad(b) => format!(
                    "- jump pad {}: {} x {} m at ({}, {}, {}), throws the player to a top at ({}, {}, {})",
                    b.name, b.w, b.d, b.x, b.y, b.z, b.to_x, b.to_y, b.to_z
                ),
                Piece::Teleporter(b) => format!(
                    "- teleporter {}: at ({}, {}, {}), comes out at ({}, {}, {}) facing {}°",
                    b.name, b.x, b.y, b.z, b.to_x, b.to_y, b.to_z, b.facing
                ),
                _ => continue,
            };
            let _ = writeln!(s, "{line}");
        }
    }

    let markers: Vec<_> = level.markers().collect();
    if !markers.is_empty() {
        let _ = writeln!(s, "\nMarkers:");
        for m in markers {
            let _ = writeln!(
                s,
                "- {} {} at ({}, {}, {}), facing {}°",
                m.marker.name(),
                m.name,
                m.x,
                m.y,
                m.z,
                m.facing
            );
        }
    }
    let lamps: Vec<_> = level
        .pieces
        .iter()
        .filter_map(|p| match p {
            Piece::Lamp(l) => Some(l),
            _ => None,
        })
        .collect();
    if !lamps.is_empty() {
        let _ = writeln!(s, "\nLamps: {}", lamps.len());
        // An imported level can have hundreds.
        const MOST: usize = 20;
        for l in lamps.iter().take(MOST) {
            let beam = if l.beam > 0.0 {
                format!(", a beam {}° wide", l.beam)
            } else {
                String::new()
            };
            let _ = writeln!(
                s,
                "- {} at ({}, {}, {}), power {}{beam}",
                l.name, l.x, l.y, l.z, l.power
            );
        }
        if lamps.len() > MOST {
            let _ = writeln!(s, "- and {} more", lamps.len() - MOST);
        }
    }
    let notes: Vec<_> = level
        .pieces
        .iter()
        .filter_map(|p| match p {
            Piece::Note(n) => Some(n),
            _ => None,
        })
        .collect();
    if !notes.is_empty() {
        let _ = writeln!(s, "\nNotes:");
        for n in notes {
            let by = if n.author.is_empty() {
                String::new()
            } else {
                format!(" ({})", n.author)
            };
            let _ = writeln!(
                s,
                "- {}{by} at ({}, {}, {}): {}",
                n.name, n.x, n.y, n.z, n.text
            );
        }
    }

    if let Some(r) = report {
        let _ = writeln!(
            s,
            "\nChecks: {} errors, {} warnings. The player can reach {:.0}% of the places to stand.",
            r.errors(),
            r.warnings(),
            r.stats.reachable * 100.0
        );
        if let Some(route) = &r.route {
            let _ = writeln!(
                s,
                "Route from start to goal: {:.1} m, about {:.1} s, {} jumps, {} rides.",
                route.length, route.seconds, route.jumps, route.rides
            );
        }
        for p in &r.problems {
            let _ = writeln!(s, "- {:?}: {}", p.severity, p.message);
        }
    }
    s
}

fn p_step(level: &Level) -> f32 {
    level.player.step
}

/// The room on the other side of an opening of room `r`, if any. It can be on
/// another storey: a window high up in a tall room.
fn neighbour<'a>(rooms: &[&'a Room], r: &Room, o: &Opening) -> Option<&'a str> {
    let offset = o.offset;
    let bottom = r.y + o.sill;
    // How much of the opening's height leads into a room.
    let seen = |n: &Room| (bottom + o.height).min(n.y + n.h) - bottom.max(n.y);
    let (x, z) = match o.side {
        Dir::North => (r.x + offset, r.z - r.d / 2.0 - 0.3),
        Dir::South => (r.x + offset, r.z + r.d / 2.0 + 0.3),
        Dir::West => (r.x - r.w / 2.0 - 0.3, r.z + offset),
        Dir::East => (r.x + r.w / 2.0 + 0.3, r.z + offset),
    };
    rooms
        .iter()
        .filter(|n| {
            n.name != r.name
                && (x - n.x).abs() <= n.w / 2.0
                && (z - n.z).abs() <= n.d / 2.0
                && seen(n) > 0.05
        })
        .max_by(|a, b| seen(a).total_cmp(&seen(b)))
        .map(|o| o.name.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::Preset;

    fn room(name: &str, x: f32, y: f32, h: f32) -> Piece {
        Piece::Room(Room {
            name: name.into(),
            x,
            y,
            w: 8.0,
            d: 8.0,
            h,
            ..Room::default()
        })
    }

    #[test]
    fn a_window_into_a_tall_room_of_another_storey_says_so() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(room("hall", 0.0, 0.0, 4.0));
        l.pieces.push(room("cellar", 8.0, -6.0, 5.0));
        l.pieces.push(Piece::Opening(Opening {
            name: "win".into(),
            room: "hall".into(),
            side: Dir::East,
            sill: 1.0,
            height: 1.5,
            ..Opening::default()
        }));
        // The cellar ends under the window.
        assert!(describe(&l, None).contains("window win on the east wall to outside"));
        l.pieces[1] = room("shaft", 8.0, -6.0, 14.0);
        assert!(describe(&l, None).contains("window win on the east wall to shaft"));
    }
}

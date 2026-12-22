//! The checks: whether the player can get everywhere they should, and the
//! design mistakes that are easy to miss (gaps too wide, doors too narrow,
//! pieces floating in the air).
//!
//! Reach works on a map of the floor: the level is cut into columns a
//! quarter metre wide, each column lists the solid spans in it, and the
//! tops a player fits on become places to stand. From the player start it
//! spreads out by walking, stepping up, dropping down and jumping, with the
//! player's own sizes.

mod advice;

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use anyhow::{Context as _, Result};
use glam::{Vec2, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::geom::{Aabb, Built, Part, Shape, build, opening_box};
use crate::level::{JumpPad, Level, Lift, Marker, MarkerType, Piece, Player, Role};

/// How serious a problem is.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// The level is broken: something cannot be reached or does not fit.
    Error,
    /// Probably a mistake.
    Warning,
    /// Worth knowing.
    Info,
}

/// One thing the checks found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Problem {
    pub severity: Severity,
    /// Which check found it: reach, jump, fit, slope, floating, overlap,
    /// marker, fall, file.
    pub check: String,
    pub message: String,
    /// Where it is, if it is somewhere.
    pub at: Option<[f32; 3]>,
    /// The pieces it is about.
    pub pieces: Vec<String>,
    /// How many problems alike this one stands for.
    #[serde(default = "one")]
    pub count: usize,
}

fn one() -> usize {
    1
}

/// The way from the player start to the goal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Route {
    /// Points along the way, at the player's feet.
    pub points: Vec<[f32; 3]>,
    /// Length in metres.
    pub length: f32,
    /// Time at walking speed (jumps at running speed), in seconds.
    pub seconds: f32,
    /// How many jumps it takes.
    pub jumps: u32,
    /// Where each jump starts.
    #[serde(default)]
    pub jumps_from: Vec<[f32; 3]>,
    /// How many jump pads, teleporters and lifts it takes.
    #[serde(default)]
    pub rides: u32,
    /// The rooms it goes through, in order.
    #[serde(default)]
    pub through: Vec<String>,
}

/// A place that the player does not get to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Unreached {
    /// Somewhere in it.
    pub at: [f32; 3],
    /// Floor area to stand on, in square metres.
    pub area: f32,
    /// The piece the player would stand on there.
    pub piece: String,
}

/// Sizes worth knowing.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Stats {
    pub pieces: usize,
    pub rooms: usize,
    /// Floor area of every room, in square metres.
    pub floor_area: f32,
    /// Share of the places to stand that the player can reach, 0 to 1.
    pub reachable: f32,
    /// The widest gap a running jump clears, in metres.
    pub jump_distance: f32,
}

/// What [`check`] found.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Report {
    pub problems: Vec<Problem>,
    /// From the start to the goal, if both exist and the goal can be reached.
    pub route: Option<Route>,
    /// The fastest way to the goal that is not much the same as `route`.
    #[serde(default)]
    pub other_route: Option<Route>,
    /// The largest places the player does not get to, largest first.
    #[serde(default)]
    pub unreached: Vec<Unreached>,
    pub stats: Stats,
    /// Places to stand, for drawing: (x, y, z) and whether the player can
    /// reach it. Not written to JSON.
    #[serde(skip)]
    pub cells: Vec<([f32; 3], bool)>,
    /// The size of one cell in [`Report::cells`].
    #[serde(skip)]
    pub cell: f32,
}

impl Report {
    pub fn errors(&self) -> usize {
        self.count(Severity::Error)
    }

    pub fn warnings(&self) -> usize {
        self.count(Severity::Warning)
    }

    fn count(&self, s: Severity) -> usize {
        let of = self.problems.iter().filter(|p| p.severity == s);
        of.map(|p| p.count).sum()
    }
}

/// The farthest drop the reach check follows.
const MAX_DROP: f32 = 30.0;
/// Jumps down are followed this far below the take-off.
const MAX_JUMP_DROP: f32 = 6.0;

/// Runs every check.
pub fn check(level: &Level) -> Report {
    let mut report = check_each(level);
    fold(&mut report.problems);
    report
}

/// The same, with every problem on its own, however many are alike.
pub fn check_each(level: &Level) -> Report {
    let built = build(level);
    let mut report = Report {
        stats: Stats {
            pieces: level.pieces.len(),
            jump_distance: level.player.jump_distance(),
            ..Stats::default()
        },
        ..Report::default()
    };
    piece_checks(level, &built, &mut report.problems);
    advice::storeys(level, &mut report.problems);
    advice::dark_rooms(level, &built, &mut report.problems);
    reach(level, &built, &mut report);
    report.problems.sort_by_key(|p| p.severity);
    report
}

/// The most problems of one kind that are listed, unless they are errors.
const MOST_ALIKE: usize = 20;

/// Lists the first few of very many alike, and counts the others in one.
pub fn fold(problems: &mut Vec<Problem>) {
    let mut kinds: Vec<(String, Severity)> = Vec::new();
    for p in problems.iter() {
        let kind = (p.check.clone(), p.severity);
        if p.severity != Severity::Error && !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    for (check, severity) in kinds {
        let alike = |p: &Problem| p.check == check && p.severity == severity;
        if problems.iter().filter(|p| alike(p)).count() <= MOST_ALIKE {
            continue;
        }
        const KEEP: usize = 3;
        let mut seen = 0;
        let mut rest = Vec::new();
        let mut last = 0;
        let mut kept = Vec::with_capacity(problems.len());
        for p in problems.drain(..) {
            if alike(&p) {
                seen += 1;
                if seen > KEEP {
                    rest.push(p);
                    continue;
                }
                last = kept.len() + 1;
            }
            kept.push(p);
        }
        let mut names: Vec<&str> = Vec::new();
        for n in rest.iter().flat_map(|p| &p.pieces) {
            if !names.contains(&n.as_str()) {
                names.push(n);
            }
        }
        let mut more = problem(
            severity,
            &check,
            format!(
                "{} more like the {KEEP} before, on {} pieces.",
                rest.len(),
                names.len()
            ),
            None,
            &names,
        );
        more.count = rest.len();
        kept.insert(last, more);
        *problems = kept;
    }
}

fn problem(
    severity: Severity,
    check: &str,
    message: String,
    at: Option<Vec3>,
    pieces: &[&str],
) -> Problem {
    Problem {
        severity,
        check: check.into(),
        message,
        at: at.map(|v| v.to_array()),
        pieces: pieces.iter().map(|s| s.to_string()).collect(),
        count: 1,
    }
}

/// Checks that need only the pieces: sizes, slopes, floating and
/// overlapping pieces.
fn piece_checks(level: &Level, built: &Built, out: &mut Vec<Problem>) {
    let player = &level.player;
    for piece in &level.pieces {
        match piece {
            Piece::Room(r) => {
                if r.ceiling && r.h < player.height + 0.1 {
                    out.push(problem(
                        Severity::Error,
                        "fit",
                        format!(
                            "Room {} is {:.2} m high inside: too low for a {:.2} m player.",
                            r.name, r.h, player.height
                        ),
                        Some(Vec3::new(r.x, r.y, r.z)),
                        &[&r.name],
                    ));
                } else if r.ceiling && r.h < player.height + player.jump {
                    out.push(problem(
                        Severity::Info,
                        "fit",
                        format!(
                            "The player hits the ceiling of {} when jumping ({:.2} m high).",
                            r.name, r.h
                        ),
                        Some(Vec3::new(r.x, r.y, r.z)),
                        &[&r.name],
                    ));
                }
            }
            Piece::Opening(o) => {
                let Some(room) = level.room(&o.room) else {
                    out.push(problem(
                        Severity::Error,
                        "file",
                        format!(
                            "Opening {} is in room {:?}, which does not exist.",
                            o.name, o.room
                        ),
                        None,
                        &[&o.name],
                    ));
                    continue;
                };
                let b = opening_box(room, o);
                let at = Some(Vec3::new(b.center().x, b.min.y, b.center().z));
                let wall_len = if o.side.along_z() { room.w } else { room.d };
                if o.offset.abs() + o.width / 2.0 > wall_len / 2.0 {
                    out.push(problem(
                        Severity::Warning,
                        "fit",
                        format!(
                            "Opening {} runs past the end of its wall ({} side of {}).",
                            o.name,
                            o.side.name(),
                            room.name
                        ),
                        at,
                        &[&o.name],
                    ));
                }
                let need_w = 2.0 * player.radius + 0.2;
                if o.sill <= player.step {
                    if o.width < need_w {
                        out.push(problem(
                            Severity::Error,
                            "fit",
                            format!(
                                "Door {} is {:.2} m wide: the player needs at least {:.2} m.",
                                o.name, o.width, need_w
                            ),
                            at,
                            &[&o.name],
                        ));
                    }
                    if o.height < player.height + 0.1 {
                        out.push(problem(
                            Severity::Error,
                            "fit",
                            format!(
                                "Door {} is {:.2} m high: the player is {:.2} m tall.",
                                o.name, o.height, player.height
                            ),
                            at,
                            &[&o.name],
                        ));
                    }
                }
            }
            Piece::Ramp(r) => {
                let run = if r.up.along_z() { r.d } else { r.w };
                let slope = r.h.atan2(run).to_degrees();
                if slope > player.slope && r.role.standable() {
                    out.push(problem(
                        Severity::Warning,
                        "slope",
                        format!(
                            "Ramp {} is {slope:.0}° steep: the player walks up {:.0}° at most.",
                            r.name, player.slope
                        ),
                        Some(Vec3::new(r.x, r.y, r.z)),
                        &[&r.name],
                    ));
                }
            }
            Piece::Stairs(s) => {
                let rise = s.h / s.step_count() as f32;
                if rise > player.step {
                    out.push(problem(
                        Severity::Warning,
                        "slope",
                        format!(
                            "Stairs {} have {:.2} m steps: the player steps up {:.2} m at most.",
                            s.name, rise, player.step
                        ),
                        Some(Vec3::new(s.x, s.y, s.z)),
                        &[&s.name],
                    ));
                }
            }
            _ => {}
        }
    }

    // Floating pieces: a block, ramp, stairs or pillar that does not start at
    // the ground (y = 0) and touches nothing, neither under it nor beside it.
    // Decoration may hang in the air, and holds nothing.
    let bounds: Vec<(usize, Aabb)> = built
        .solids
        .iter()
        .filter(|s| s.role != Role::Deco)
        .map(|s| (s.piece, s.shape.bounds()))
        .collect();
    let lowest = bounds
        .iter()
        .map(|(_, b)| b.min.y)
        .fold(f32::INFINITY, f32::min);
    for (i, piece) in level.pieces.iter().enumerate() {
        if !matches!(
            piece,
            Piece::Block(_) | Piece::Ramp(_) | Piece::Stairs(_) | Piece::Pillar(_)
        ) || piece.role() == Some(Role::Deco)
        {
            continue;
        }
        let Some(pos) = piece.position() else {
            continue;
        };
        let bottom = pos[1];
        // The ground, or the lowest thing there is.
        if bottom.abs() < 0.01 || bottom < lowest + 0.05 {
            continue;
        }
        const NEAR: Vec3 = Vec3::splat(0.05);
        let mine: Vec<Aabb> = bounds
            .iter()
            .filter(|(piece, _)| *piece == i)
            .map(|(_, b)| Aabb {
                min: b.min - NEAR,
                max: b.max + NEAR,
            })
            .collect();
        let supported = bounds.iter().any(|(piece, b)| {
            *piece != i
                // What only rests on it does not hold it.
                && b.min.y < bottom + 0.05
                && mine.iter().any(|m| !m.intersection(b).is_empty())
        });
        if !supported {
            out.push(problem(
                Severity::Warning,
                "floating",
                format!(
                    "{} {} floats: nothing is under or beside it at {:.2} m.",
                    piece.kind(),
                    piece.name(),
                    bottom
                ),
                Some(Vec3::from(pos)),
                &[piece.name()],
            ));
        }
    }

    // Overlapping pieces (not rooms: blocks against walls are normal).
    let loose: Vec<(usize, Aabb)> = built
        .solids
        .iter()
        .filter(|s| !matches!(s.part, Part::Floor | Part::Wall(_) | Part::Ceiling))
        // Free-form solids are made to fit together at angles, which their
        // boxes do not show. Water is there to be in the way of things, and
        // decoration is not in the way.
        .filter(|s| !matches!(s.shape, Shape::Hull(_)) && s.role.collides())
        // Stones stand in lava, and that is fine.
        .filter(|s| s.role != Role::Danger)
        .map(|s| (s.piece, s.shape.bounds()))
        .collect();
    let mut reported = std::collections::HashSet::new();
    for (k, (a, ab)) in loose.iter().enumerate() {
        for (b, bb) in &loose[k + 1..] {
            if a == b || reported.contains(&(*a, *b)) {
                continue;
            }
            let inter = ab.intersection(bb);
            if !inter.is_empty() && inter.volume() > 0.01 {
                reported.insert((*a, *b));
                let (pa, pb) = (&level.pieces[*a], &level.pieces[*b]);
                out.push(problem(
                    Severity::Info,
                    "overlap",
                    format!("{} and {} overlap.", pa.name(), pb.name()),
                    Some(inter.center()),
                    &[pa.name(), pb.name()],
                ));
            }
        }
    }

    // Markers inside solid shapes, and the start and goal.
    for m in level.markers() {
        if m.marker == MarkerType::Camera {
            continue;
        }
        let chest = Vec3::new(m.x, m.y + level.player.height * 0.5, m.z);
        if let Some(s) = built
            .solids
            .iter()
            .find(|s| s.role.collides() && s.shape.contains(chest))
        {
            out.push(problem(
                Severity::Error,
                "marker",
                format!(
                    "{} {} is inside {}.",
                    m.marker.name(),
                    m.name,
                    level.pieces[s.piece].name()
                ),
                Some(Vec3::new(m.x, m.y, m.z)),
                &[&m.name, level.pieces[s.piece].name()],
            ));
        }
    }
    for piece in &level.pieces {
        let Piece::Teleporter(t) = piece else {
            continue;
        };
        let chest = Vec3::new(t.to_x, t.to_y + level.player.height * 0.5, t.to_z);
        if let Some(s) = built
            .solids
            .iter()
            .find(|s| s.role.collides() && s.shape.contains(chest))
        {
            let inside = level.pieces[s.piece].name();
            out.push(problem(
                Severity::Error,
                "marker",
                format!("The way out of teleporter {} is inside {inside}.", t.name),
                Some(chest),
                &[&t.name, inside],
            ));
            continue;
        }
        // The body, standing there or fallen down to what is under it.
        let half = Vec3::new(level.player.radius, 0.0, level.player.radius);
        let feet = Vec3::new(t.to_x, t.to_y, t.to_z);
        let body = Aabb::new(feet - half, feet + half + Vec3::Y * level.player.height);
        let ground = built
            .solids
            .iter()
            .filter(|s| s.role.collides())
            .filter_map(|s| Some((s, s.shape.top_at(t.to_x, t.to_z)?)))
            .filter(|(_, top)| *top <= t.to_y + level.player.step)
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(s, _)| s);
        let burns = |s: &&crate::geom::Solid| s.role == Role::Danger;
        let touches = built
            .solids
            .iter()
            .filter(burns)
            .find(|s| !s.shape.bounds().intersection(&body).is_empty());
        if let Some(s) = touches.or(ground.filter(burns)) {
            let danger = level.pieces[s.piece].name();
            out.push(problem(
                Severity::Error,
                "marker",
                format!(
                    "Teleporter {} comes out in {danger}, which is a danger: the run ends there.",
                    t.name
                ),
                Some(feet),
                &[&t.name, danger],
            ));
        }
    }
    let starts = level
        .markers()
        .filter(|m| m.marker == MarkerType::Start)
        .count();
    if starts == 0 {
        out.push(problem(
            Severity::Error,
            "marker",
            "The level has no player start: add a start marker.".into(),
            None,
            &[],
        ));
    } else if starts > 1 {
        out.push(problem(
            Severity::Warning,
            "marker",
            format!(
                "The level has {starts} player starts: the first one is used. Make the others spawn markers."
            ),
            None,
            &[],
        ));
    }
    if !level.markers().any(|m| m.marker == MarkerType::Goal) {
        out.push(problem(
            Severity::Info,
            "marker",
            "The level has no goal marker, so there is no route to check.".into(),
            None,
            &[],
        ));
    }
}

/// One column's solid span.
#[derive(Debug, Clone, Copy)]
struct Span {
    y0: f32,
    y1: f32,
    /// The top can be stood on.
    standable: bool,
    /// The piece whose top it is.
    piece: usize,
}

/// The level cut into columns.
pub struct Field {
    origin: Vec2,
    cell: f32,
    nx: usize,
    nz: usize,
    cols: Vec<Vec<Span>>,
    /// The bottoms and tops of dangers in each column. Empty without any.
    dangers: Vec<Vec<(f32, f32)>>,
    /// Where jump pads throw the player.
    pads: Vec<Aabb>,
}

impl Field {
    fn new(level: &Level, built: &Built) -> Option<Self> {
        let b = built.bounds?;
        let area = (b.size().x + 2.0) * (b.size().z + 2.0);
        // Big levels get coarser columns to keep the check quick.
        let cell = if area > 250_000.0 {
            1.0
        } else if area > 60_000.0 {
            0.5
        } else {
            0.25
        };
        let origin = Vec2::new(b.min.x - 1.0, b.min.z - 1.0);
        let nx = ((b.size().x + 2.0) / cell).ceil() as usize + 1;
        let nz = ((b.size().z + 2.0) / cell).ceil() as usize + 1;
        let mut cols: Vec<Vec<Span>> = vec![Vec::new(); nx * nz];
        let mut dangers = if built.solids.iter().any(|s| s.role == Role::Danger) {
            vec![Vec::new(); nx * nz]
        } else {
            Vec::new()
        };
        let pads = level
            .pieces
            .iter()
            .filter_map(|p| match p {
                Piece::JumpPad(p) => Some(Aabb::footprint(p.x, p.y, p.z, p.w, p.h, p.d)),
                _ => None,
            })
            .collect();
        // A shape covers a column when it reaches into the middle 60% of it.
        let half = cell * 0.3;
        for s in &built.solids {
            if !s.role.collides() {
                continue;
            }
            let sb = s.shape.bounds();
            let standable = s.role.standable();
            // One thin enough to lie between the middles of two columns is in
            // the column its own middle is in, or the way through it would
            // seem open.
            let thin = |c: f32, axis: usize| {
                let mid = (sb.min[axis] + sb.max[axis]) / 2.0;
                let slips = sb.max[axis] - sb.min[axis] <= cell - 2.0 * half + 1e-3;
                let here = mid >= c - cell / 2.0 && mid < c + cell / 2.0;
                if slips && here { mid } else { c }
            };
            let ix0 = (((sb.min.x - origin.x) / cell).floor() as isize).max(0) as usize;
            let iz0 = (((sb.min.z - origin.y) / cell).floor() as isize).max(0) as usize;
            let ix1 = (((sb.max.x - origin.x) / cell).ceil() as usize).min(nx - 1);
            let iz1 = (((sb.max.z - origin.y) / cell).ceil() as usize).min(nz - 1);
            for iz in iz0..=iz1 {
                for ix in ix0..=ix1 {
                    let c = origin + Vec2::new(ix as f32 + 0.5, iz as f32 + 0.5) * cell;
                    let at = Vec2::new(thin(c.x, 0), thin(c.y, 2));
                    if let Some(cover) = s.shape.cover(at.x, at.y, half) {
                        if s.role == Role::Danger {
                            dangers[iz * nx + ix].push((cover.bottom, cover.top));
                        }
                        cols[iz * nx + ix].push(Span {
                            y0: cover.bottom,
                            y1: cover.top,
                            standable: standable && cover.slope <= level.player.slope,
                            piece: s.piece,
                        });
                    }
                }
            }
        }
        for col in &mut cols {
            col.sort_by(|a, b| a.y0.total_cmp(&b.y0));
            let mut merged: Vec<Span> = Vec::with_capacity(col.len());
            for s in col.drain(..) {
                if let Some(last) = merged.last_mut()
                    && s.y0 <= last.y1 + 0.01
                {
                    if s.y1 >= last.y1 {
                        // The higher top decides; at the same height either
                        // one being standable is enough.
                        let same = (s.y1 - last.y1).abs() < 1e-3;
                        last.standable = if same {
                            last.standable || s.standable
                        } else {
                            s.standable
                        };
                        if !same || s.standable {
                            last.piece = s.piece;
                        }
                        last.y1 = s.y1;
                    }
                    continue;
                }
                merged.push(s);
            }
            *col = merged;
        }
        Some(Self {
            origin,
            cell,
            nx,
            nz,
            cols,
            dangers,
            pads,
        })
    }

    fn col(&self, ix: isize, iz: isize) -> Option<&[Span]> {
        if ix < 0 || iz < 0 || ix as usize >= self.nx || iz as usize >= self.nz {
            return None;
        }
        Some(&self.cols[iz as usize * self.nx + ix as usize])
    }

    fn center(&self, ix: usize, iz: usize) -> Vec2 {
        self.origin + Vec2::new(ix as f32 + 0.5, iz as f32 + 0.5) * self.cell
    }

    fn index_of(&self, x: f32, z: f32) -> (isize, isize) {
        (
            ((x - self.origin.x) / self.cell).floor() as isize,
            ((z - self.origin.y) / self.cell).floor() as isize,
        )
    }

    /// A player with these feet would touch a danger in this column.
    fn burns(&self, ix: isize, iz: isize, y: f32, height: f32) -> bool {
        if self.dangers.is_empty() || self.col(ix, iz).is_none() {
            return false;
        }
        self.dangers[iz as usize * self.nx + ix as usize]
            .iter()
            .any(|(y0, y1)| *y1 > y - 0.05 && *y0 < y + height)
    }

    /// Something solid in this column between `y0` and `y1`.
    fn blocked(&self, ix: isize, iz: isize, y0: f32, y1: f32) -> bool {
        self.col(ix, iz)
            .is_some_and(|c| c.iter().any(|s| s.y1 > y0 && s.y0 < y1))
    }
}

#[derive(Debug, Clone, Copy)]
struct Node {
    ix: usize,
    iz: usize,
    y: f32,
    piece: usize,
}

/// How the player gets from one place to the next.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Via {
    Walk,
    Jump,
    /// On a jump pad, a teleporter or a lift.
    Ride,
}

#[derive(Debug, Clone, Copy)]
struct Link {
    to: u32,
    cost: f32,
    via: Via,
}

/// The places a player can stand, and how they connect.
struct Graph {
    nodes: Vec<Node>,
    links: Vec<Vec<Link>>,
    /// Nodes in each column.
    by_col: Vec<Vec<u32>>,
    /// Extra cost of passing a node, higher near edges, so routes keep to
    /// the middle of floors and stairs rather than their rims.
    penalty: Vec<f32>,
    /// Jump pads that throw the player where there is nothing to land on.
    lost_pads: Vec<usize>,
    /// The ways through the air from jump pads: the node a pad is on, and
    /// where the feet are after how many seconds.
    flights: Vec<(u32, Vec<(f32, Vec3)>)>,
}

fn graph(level: &Level, f: &Field) -> Graph {
    let p = &level.player;
    let mut nodes = Vec::new();
    let mut by_col: Vec<Vec<u32>> = vec![Vec::new(); f.nx * f.nz];
    // Columns around a node the player's body takes up.
    let reach = (p.radius / f.cell).ceil() as isize;
    let mut around = Vec::new();
    // Farther from what kills: a touch is enough.
    let mut near = Vec::new();
    let reach = reach + 1;
    for dz in -reach..=reach {
        for dx in -reach..=reach {
            let d = Vec2::new(dx as f32, dz as f32).length() * f.cell;
            if (dx, dz) != (0, 0) && d <= p.radius + f.cell * 0.25 {
                around.push((dx, dz));
            }
            if d <= p.radius + f.cell * 0.5 + 0.05 {
                near.push((dx, dz));
            }
        }
    }
    for iz in 0..f.nz {
        for ix in 0..f.nx {
            let col = &f.cols[iz * f.nx + ix];
            for (k, s) in col.iter().enumerate() {
                if !s.standable {
                    continue;
                }
                let room = col.get(k + 1).map_or(f32::INFINITY, |n| n.y0) - s.y1;
                if room < p.height {
                    continue;
                }
                let tight = around.iter().any(|&(dx, dz)| {
                    f.blocked(
                        ix as isize + dx,
                        iz as isize + dz,
                        s.y1 + p.step,
                        s.y1 + p.height,
                    )
                });
                let burns = near
                    .iter()
                    .any(|&(dx, dz)| f.burns(ix as isize + dx, iz as isize + dz, s.y1, p.height));
                if tight || burns {
                    continue;
                }
                by_col[iz * f.nx + ix].push(nodes.len() as u32);
                nodes.push(Node {
                    ix,
                    iz,
                    y: s.y1,
                    piece: s.piece,
                });
            }
        }
    }

    let mut links: Vec<Vec<Link>> = vec![Vec::new(); nodes.len()];
    let col_nodes = |ix: isize, iz: isize| -> &[u32] {
        if ix < 0 || iz < 0 || ix as usize >= f.nx || iz as usize >= f.nz {
            &[]
        } else {
            &by_col[iz as usize * f.nx + ix as usize]
        }
    };
    // The free height above a node's floor in its column.
    let headroom = |n: &Node| -> f32 {
        f.col(n.ix as isize, n.iz as isize)
            .and_then(|c| c.iter().find(|s| s.y0 > n.y + 0.01))
            .map_or(f32::INFINITY, |s| s.y0)
    };
    let mut edge = vec![false; nodes.len()];
    for (a, na) in nodes.iter().enumerate() {
        for dz in -1isize..=1 {
            for dx in -1isize..=1 {
                if (dx, dz) == (0, 0) {
                    continue;
                }
                let (bx, bz) = (na.ix as isize + dx, na.iz as isize + dz);
                let dist = Vec2::new(dx as f32, dz as f32).length() * f.cell;
                let mut level_ground = false;
                for &b in col_nodes(bx, bz) {
                    let nb = &nodes[b as usize];
                    let dy = nb.y - na.y;
                    if dy.abs() <= p.step {
                        level_ground = true;
                        links[a].push(Link {
                            to: b,
                            cost: dist / p.walk,
                            via: Via::Walk,
                        });
                    } else if dy < 0.0 && -dy <= MAX_DROP {
                        // Step off: room to pass over the lower floor.
                        if headroom(nb) >= na.y + p.height
                            && (-dy < p.height || fall_clear(f, nb, na.y, &around, p))
                        {
                            links[a].push(Link {
                                to: b,
                                cost: dist / p.walk + (2.0 * -dy / p.gravity).sqrt(),
                                via: Via::Walk,
                            });
                        }
                    } else if dy > 0.0 && dy <= p.jump {
                        // Jump straight up onto something next to you.
                        if headroom(na) >= nb.y + p.height * 0.5 {
                            links[a].push(Link {
                                to: b,
                                cost: dist / p.walk + 2.0 * p.jump_speed() / p.gravity,
                                via: Via::Jump,
                            });
                        }
                    }
                }
                if !level_ground {
                    edge[a] = true;
                }
            }
        }
    }

    // Running jumps across gaps, from the edges of floors. This is nearly all
    // of the check's work, so the edges are shared out between threads.
    let hops = hops(p, f.cell);
    let jumps_from = |a: u32, out: &mut Vec<(u32, Link)>| {
        let na = &nodes[a as usize];
        for hop in &hops {
            let (bx, bz) = (na.ix as isize + hop.dx, na.iz as isize + hop.dz);
            // The highest landing in that column the jump reaches.
            let mut best: Option<u32> = None;
            for &b in col_nodes(bx, bz) {
                let nb = &nodes[b as usize];
                let dy = nb.y - na.y;
                if dy < -MAX_JUMP_DROP || dy > p.jump {
                    continue;
                }
                // Short of the full distance: players rarely jump from
                // the very edge.
                let Some(reach) = p.jump_reach(dy) else {
                    continue;
                };
                if hop.d > reach * 0.92 {
                    continue;
                }
                if best.is_none_or(|o| nodes[o as usize].y < nb.y) {
                    best = Some(b);
                }
            }
            let Some(b) = best else { continue };
            let nb = &nodes[b as usize];
            // Only worth it when walking does not already connect them.
            if (nb.y - na.y).abs() <= p.step && !gap_between(f, na, nb, hop, p.step) {
                continue;
            }
            if !arc_clear(f, level, na, nb, hop) {
                // Under a low ceiling the player steps off instead.
                if steps_off(f, p, na, nb, hop) {
                    let link = Link {
                        to: b,
                        cost: hop.d / p.walk + (2.0 * (na.y - nb.y) / p.gravity).sqrt(),
                        via: Via::Walk,
                    };
                    out.push((a, link));
                }
                continue;
            }
            // Players go around danger rather than over it, if they can.
            let mut risk = 0.0;
            if over_danger(f, na, nb, p.height) {
                risk += 3.0;
            }
            // Around a rail, too, rather than over it.
            if over_something(f, na, nb, hop, p) {
                risk += 3.0;
            }
            let link = Link {
                to: b,
                cost: hop.d / p.run + 2.0 * p.jump_speed() / p.gravity + risk,
                via: Via::Jump,
            };
            out.push((a, link));
        }
    };
    let edges: Vec<u32> = (0..nodes.len() as u32)
        .filter(|&a| edge[a as usize])
        .collect();
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(8);
    // Small parts, taken as threads come free: some places have far more
    // jumps to try than others.
    let parts: Vec<&[u32]> = edges.chunks(32).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        loop {
            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(part) = parts.get(i) else {
                return done;
            };
            let mut found = Vec::new();
            for &a in *part {
                jumps_from(a, &mut found);
            }
            done.push((i, found));
        }
    };
    let mut found = std::thread::scope(|s| {
        let others: Vec<_> = (1..threads.min(parts.len()))
            .map(|_| s.spawn(work))
            .collect();
        let mut found = work();
        for t in others {
            found.extend(t.join().expect("the jump search does not panic"));
        }
        found
    });
    // Back in order, so a level always gets the same report.
    found.sort_by_key(|(i, _)| *i);
    for (a, link) in found.into_iter().flat_map(|(_, links)| links) {
        links[a as usize].push(link);
    }
    let spots = Spots {
        f,
        nodes: &nodes,
        by_col: &by_col,
        player: p,
    };
    let mut lost_pads = Vec::new();
    let mut flights = Vec::new();
    // Nobody walks across a jump pad: from where it is touched, the only way
    // on is through the air.
    let pads: Vec<(Aabb, &JumpPad)> = level
        .pieces
        .iter()
        .filter_map(|piece| match piece {
            Piece::JumpPad(pad) => Some((
                Aabb::footprint(pad.x, pad.y, pad.z, pad.w, pad.h, pad.d),
                pad,
            )),
            _ => None,
        })
        .collect();
    let mut centers = Vec::new();
    for (b, _) in &pads {
        let on = spots.touching(b);
        let Some(on) = on else { continue };
        centers.push(on);
        let c = Vec2::new(b.center().x, b.center().z);
        let half = b.size() / 2.0 + p.radius * 0.5;
        let touched: Vec<u32> = spots
            .around(c, half.x, half.z)
            .filter(|&n| {
                let at = spots.at(n);
                (at.x - c.x).abs() < half.x
                    && (at.z - c.y).abs() < half.z
                    && at.y < b.max.y
                    && at.y + p.height > b.min.y
            })
            .collect();
        for n in touched {
            links[n as usize].clear();
            if n != on && !centers.contains(&n) {
                links[n as usize].push(Link {
                    to: on,
                    cost: spots.at(n).distance(spots.at(on)) / p.run,
                    via: Via::Walk,
                });
            }
        }
    }
    for (i, piece) in level.pieces.iter().enumerate() {
        match piece {
            Piece::JumpPad(pad) => {
                let b = Aabb::footprint(pad.x, pad.y, pad.z, pad.w, pad.h, pad.d);
                let Some(on) = spots.touching(&b) else {
                    continue;
                };
                let (landings, flight) = spots.landings(pad, &pads);
                if landings.is_empty() {
                    lost_pads.push(i);
                } else {
                    flights.push((on, flight));
                }
                links[on as usize].extend(landings);
            }
            Piece::Teleporter(t) => {
                let b = Aabb::footprint(t.x, t.y, t.z, t.w, t.h, t.d);
                let out = node_under(f, &nodes, &by_col, t.to_x, t.to_y, t.to_z, p.step);
                if let (Some(on), Some(to)) = (spots.touching(&b), out) {
                    links[on as usize].push(Link {
                        to,
                        cost: 0.1,
                        via: Via::Ride,
                    });
                }
            }
            Piece::Lift(l) => {
                for (from, link) in spots.lift(l) {
                    links[from as usize].push(link);
                }
            }
            _ => {}
        }
    }

    // How many walking steps each node is from an edge (up to EDGE_CELLS).
    const EDGE_CELLS: u32 = 4;
    let mut dist = vec![u32::MAX; nodes.len()];
    let mut queue = std::collections::VecDeque::new();
    for (i, &e) in edge.iter().enumerate() {
        if e {
            dist[i] = 0;
            queue.push_back(i as u32);
        }
    }
    while let Some(n) = queue.pop_front() {
        let d = dist[n as usize];
        if d >= EDGE_CELLS {
            continue;
        }
        for l in &links[n as usize] {
            if l.via == Via::Walk && dist[l.to as usize] == u32::MAX {
                dist[l.to as usize] = d + 1;
                queue.push_back(l.to);
            }
        }
    }
    let penalty = dist
        .iter()
        .map(|&d| {
            let d = d.min(EDGE_CELLS) as f32;
            0.12 * (1.0 - d / EDGE_CELLS as f32)
        })
        .collect();
    Graph {
        nodes,
        links,
        by_col,
        penalty,
        lost_pads,
        flights,
    }
}

/// Finds places to stand for the pieces that carry the player.
struct Spots<'a> {
    f: &'a Field,
    nodes: &'a [Node],
    by_col: &'a [Vec<u32>],
    player: &'a Player,
}

impl Spots<'_> {
    fn at(&self, n: u32) -> Vec3 {
        let node = &self.nodes[n as usize];
        let c = self.f.center(node.ix, node.iz);
        Vec3::new(c.x, node.y, c.y)
    }

    /// The nodes in columns within `x` and `z` of `c`.
    fn around(&self, c: Vec2, x: f32, z: f32) -> impl Iterator<Item = u32> + '_ {
        let f = self.f;
        let clamp = |v: isize, n: usize| v.clamp(0, n as isize) as usize;
        let (x0, z0) = f.index_of(c.x - x, c.y - z);
        let (x1, z1) = f.index_of(c.x + x, c.y + z);
        let xs = clamp(x0, f.nx)..clamp(x1 + 1, f.nx);
        (clamp(z0, f.nz)..clamp(z1 + 1, f.nz))
            .flat_map(move |iz| xs.clone().map(move |ix| iz * f.nx + ix))
            .flat_map(|col| self.by_col[col].iter().copied())
    }

    /// The place nearest the middle of `b` where the player touches it.
    fn touching(&self, b: &Aabb) -> Option<u32> {
        let c = b.center();
        // Pressed against a wall it is in, too.
        let half = b.size() / 2.0 + self.player.radius + self.f.cell * 0.5;
        self.around(Vec2::new(c.x, c.z), half.x, half.z)
            .filter(|&n| {
                let y = self.nodes[n as usize].y;
                y <= b.max.y && y + self.player.height >= b.min.y
            })
            .min_by(|&m, &n| {
                let far = |n: u32| (self.at(n) - c).with_y(0.0).length_squared();
                far(m).total_cmp(&far(n))
            })
    }

    /// Where the player can come down from a jump pad, steering a little, and
    /// the way there without steering.
    fn landings(&self, pad: &JumpPad, pads: &[(Aabb, &JumpPad)]) -> (Vec<Link>, Vec<(f32, Vec3)>) {
        const DT: f32 = 0.02;
        let p = self.player;
        let (mut v, _) = pad.launch(p.gravity);
        let mut at = Vec3::new(pad.x, pad.y, pad.z);
        let blocked = |at: Vec3| {
            let (ix, iz) = self.f.index_of(at.x, at.z);
            self.f.blocked(ix, iz, at.y + p.step, at.y + p.height * 0.9)
        };
        let mut best: std::collections::BTreeMap<u32, f32> = Default::default();
        let mut flight = Vec::new();
        let mut t = 0.0;
        let mut from = pad;
        let mut throws = 0;
        while t < 12.0 {
            t += DT;
            v.y -= p.gravity * DT;
            let mut next = at + v * DT;
            // Straight into another pad.
            let other = pads.iter().find(|(b, other)| {
                let near = Vec3::new(p.radius * 0.5, 0.0, p.radius * 0.5);
                *other != from
                    && next.clamp(b.min - near, b.max + near).with_y(0.0) == next.with_y(0.0)
                    && next.y < b.max.y
                    && next.y + p.height > b.min.y
            });
            if let Some((_, other)) = other
                && throws < 4
            {
                throws += 1;
                from = other;
                (v, _) = other.launch(p.gravity);
            }
            if t > 0.1 && blocked(next) {
                if v.y > 0.0 && blocked(at.with_y(next.y)) {
                    // A ceiling.
                    v.y = 0.0;
                    next.y = at.y;
                }
                if blocked(next) {
                    // A wall: straight up or down along it.
                    (v.x, v.z) = (0.0, 0.0);
                    (next.x, next.z) = (at.x, at.z);
                }
            }
            if v.y <= 0.0 {
                // Players steer in the air. This is less than they can.
                let steer = (0.2 * p.run * t * t).min(5.0);
                let c = Vec2::new(next.x, next.z);
                for n in self.around(c, steer, steer) {
                    let y = self.nodes[n as usize].y;
                    if y > at.y || y <= next.y || best.contains_key(&n) {
                        continue;
                    }
                    let to = self.at(n);
                    let way = (to - next).with_y(0.0);
                    let far = way.length();
                    if far > steer {
                        continue;
                    }
                    let looks = (far / self.f.cell).ceil().max(1.0) as usize;
                    let open = (0..looks)
                        .all(|k| !blocked(next.with_y(y) + way * (k as f32 / looks as f32)));
                    if open {
                        // Straight ahead is easier than to the side.
                        best.insert(n, t + far * 0.1);
                    }
                }
                let (ix, iz) = self.f.index_of(next.x, next.z);
                let landed = self
                    .f
                    .col(ix, iz)
                    .is_none_or(|c| c.iter().any(|s| s.y1 <= at.y && s.y1 > next.y));
                if landed {
                    break;
                }
            }
            at = next;
            flight.push((t, at));
        }
        let links = best
            .into_iter()
            .map(|(to, cost)| Link {
                to,
                cost,
                via: Via::Ride,
            })
            .collect();
        (links, flight)
    }

    /// The ways a lift connects: from its top where it starts to the floor
    /// around its other end, and back.
    fn lift(&self, l: &Lift) -> Vec<(u32, Link)> {
        let p = self.player;
        let start = Vec2::new(l.x, l.z);
        let on = self
            .around(start, l.w / 2.0, l.d / 2.0)
            .filter(|&n| (self.nodes[n as usize].y - (l.y + l.h)).abs() < 0.05)
            .min_by(|&m, &n| {
                let far = |n: u32| {
                    let at = self.at(n);
                    Vec2::new(at.x, at.z).distance_squared(start)
                };
                far(m).total_cmp(&far(n))
            });
        let Some(on) = on else {
            return Vec::new();
        };
        let reach = p.radius + 2.0 * self.f.cell;
        let end = Vec2::new(l.to_x, l.to_z);
        // One that goes straight up and down also passes the floors between.
        let upright = end.distance(start) < 0.1;
        let (low, high) = (l.y.min(l.to_y) + l.h, l.y.max(l.to_y) + l.h);
        self.around(end, l.w / 2.0 + reach, l.d / 2.0 + reach)
            .filter(|&n| {
                let y = self.nodes[n as usize].y;
                let there = (y - (l.to_y + l.h)).abs() <= p.step;
                n != on && (there || upright && y > low + p.step && y < high)
            })
            .flat_map(|n| {
                let link = |to| Link {
                    to,
                    cost: l.wait + l.seconds,
                    via: Via::Ride,
                };
                [(on, link(n)), (n, link(on))]
            })
            .collect()
    }
}

/// A jump from one column to another, some columns away.
struct Hop {
    dx: isize,
    dz: isize,
    /// How far it is, in metres.
    d: f32,
    /// The columns under the straight line between the two, relative to the
    /// first, each with how far along it is (0 to 1).
    path: Vec<(isize, isize, f32)>,
    /// From the middle of the body to its side and to its back, in columns.
    side: (isize, isize),
    back: (isize, isize),
}

/// Every jump the player could make on this grid, however far down it goes.
fn hops(p: &Player, cell: f32) -> Vec<Hop> {
    let max_reach = p.jump_reach(-MAX_JUMP_DROP).unwrap_or(0.0);
    let r = (max_reach / cell).ceil() as isize;
    let mut out = Vec::new();
    for dz in -r..=r {
        for dx in -r..=r {
            if dx.abs() <= 1 && dz.abs() <= 1 {
                continue;
            }
            let along = Vec2::new(dx as f32, dz as f32);
            let d = along.length() * cell;
            if d > max_reach {
                continue;
            }
            // Two looks per column width.
            let n = (along.length() * 2.0).ceil() as usize;
            let path = (1..n)
                .map(|i| {
                    let t = i as f32 / n as f32;
                    let at = (along * t + 0.5).floor();
                    (at.x as isize, at.y as isize, t)
                })
                .collect();
            let to = along.normalize() * (p.radius * 0.9 / cell);
            let columns = |v: Vec2| (v.x.round() as isize, v.y.round() as isize);
            let (side, back) = (columns(to.perp()), columns(-to));
            out.push(Hop {
                dx,
                dz,
                d,
                path,
                side,
                back,
            });
        }
    }
    out
}

/// There is no floor to walk on somewhere on the straight line between two
/// places at about the same height.
fn gap_between(f: &Field, a: &Node, b: &Node, hop: &Hop, step: f32) -> bool {
    hop.path.iter().any(|&(dx, dz, t)| {
        let y = a.y + (b.y - a.y) * t;
        !f.col(a.ix as isize + dx, a.iz as isize + dz)
            .is_some_and(|c| c.iter().any(|s| s.standable && (s.y1 - y).abs() <= step))
    })
}

/// A jump from `a` to `b` does not pass through anything solid.
fn arc_clear(f: &Field, level: &Level, a: &Node, b: &Node, hop: &Hop) -> bool {
    let p = &level.player;
    let dy = b.y - a.y;
    // The way of a thrown thing that comes down at the other end.
    let up = p.jump_speed();
    let time = (up + (up * up - 2.0 * p.gravity * dy).max(0.0).sqrt()) / p.gravity;
    let bow = p.gravity * time * time / 2.0 * 0.95;
    let feet = |t: f32| a.y + dy * t + bow * t * (1.0 - t);
    // Everything the body passes on its way over a column, so that no thin
    // floor slips through between two looks.
    let half = 0.5 / (hop.path.len() + 1) as f32;
    let clear = |by: (isize, isize), lift: f32| {
        hop.path.iter().all(|&(dx, dz, t)| {
            let (before, after) = (feet(t - half), feet(t + half));
            !f.blocked(
                a.ix as isize + dx + by.0,
                a.iz as isize + dz + by.1,
                before.min(after) + lift,
                before.max(after) + p.height * 0.9,
            )
        })
    };
    let end = f.blocked(
        b.ix as isize,
        b.iz as isize,
        b.y + p.step,
        feet(1.0 - half) + p.height * 0.9,
    );
    if end {
        return false;
    }
    // The sides of the body scrape over a little more than its middle.
    let (sx, sz) = hop.side;
    clear((0, 0), 0.05)
        && clear((sx, sz), p.step)
        && clear((-sx, -sz), p.step)
        && clear(hop.back, p.step)
        // A jump into a jump pad ends there.
        && !f.pads.iter().any(|pad| {
            let hits = |x: Vec2, y: f32| {
                let r = p.radius * 0.7;
                pad.min.x - r < x.x
                    && x.x < pad.max.x + r
                    && pad.min.z - r < x.y
                    && x.y < pad.max.z + r
                    && y < pad.max.y
                    && y + p.height > pad.min.y
            };
            !hits(f.center(b.ix, b.iz), b.y)
                && hop.path.iter().any(|&(dx, dz, t)| {
                    let ix = (a.ix as isize + dx) as usize;
                    let iz = (a.iz as isize + dz) as usize;
                    hits(f.center(ix, iz), feet(t))
                })
        })
}

/// The player walks over the edge at `a` and lands at `b`, right below: no
/// farther than its body needs to get past the edge.
fn steps_off(f: &Field, p: &Player, a: &Node, b: &Node, hop: &Hop) -> bool {
    if a.y - b.y <= p.step || a.y - b.y > MAX_DROP || hop.d > p.radius * 2.0 + f.cell {
        return false;
    }
    let (sx, sz) = hop.side;
    let sides = [(0, 0), (sx, sz), (-sx, -sz)];
    let free = |dx: isize, dz: isize, from: f32| {
        sides.iter().all(|(x, z)| {
            let (ix, iz) = (a.ix as isize + dx + x, a.iz as isize + dz + z);
            !f.blocked(ix, iz, from, a.y + p.height * 0.9)
        })
    };
    hop.path
        .iter()
        .all(|&(dx, dz, _)| free(dx, dz, a.y + p.step))
        && free(hop.dx, hop.dz, b.y + p.step)
}

/// There is room for a body to fall from the height `from` down to `b`,
/// right over it or a little farther out from the edge.
fn fall_clear(f: &Field, b: &Node, from: f32, body: &[(isize, isize)], p: &Player) -> bool {
    let near = (p.radius / f.cell).ceil() as isize;
    let clear = |dx: isize, dz: isize| {
        let (ix, iz) = (b.ix as isize + dx, b.iz as isize + dz);
        std::iter::once(&(0, 0))
            .chain(body)
            .all(|&(x, z)| !f.blocked(ix + x, iz + z, b.y + p.step, from + p.height * 0.9))
    };
    clear(0, 0)
        || (-near..=near).any(|dz| (-near..=near).any(|dx| (dx, dz) != (0, 0) && clear(dx, dz)))
}

#[derive(PartialEq)]
struct Visit(f32, u32);
impl Eq for Visit {}
impl PartialOrd for Visit {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Visit {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0)
    }
}

/// The node a marker stands on: in its column (or next to it), the highest
/// floor not above its feet.
fn node_under(
    f: &Field,
    nodes: &[Node],
    by_col: &[Vec<u32>],
    x: f32,
    y: f32,
    z: f32,
    step: f32,
) -> Option<u32> {
    let (ix, iz) = f.index_of(x, z);
    let mut best: Option<(f32, u32)> = None;
    for r in 0..=2isize {
        for dz in -r..=r {
            for dx in -r..=r {
                if dx.abs().max(dz.abs()) != r {
                    continue;
                }
                let (cx, cz) = (ix + dx, iz + dz);
                if cx < 0 || cz < 0 || cx as usize >= f.nx || cz as usize >= f.nz {
                    continue;
                }
                for &n in &by_col[cz as usize * f.nx + cx as usize] {
                    let ny = nodes[n as usize].y;
                    if ny <= y + step + 0.05 && y - ny <= 1.5 {
                        let score = (y - ny).abs() + r as f32;
                        if best.is_none_or(|(s, _)| score < s) {
                            best = Some((score, n));
                        }
                    }
                }
            }
        }
        if best.is_some() {
            break;
        }
    }
    best.map(|(_, n)| n)
}

/// Where a player's feet can be to take a pickup: touching it with any part
/// of the body, or nearly. The lowest and the highest corner.
pub fn touch(p: &Player, m: &Marker) -> Aabb {
    let side = p.radius + 0.6;
    Aabb::new(
        Vec3::new(m.x - side, m.y - p.height * 0.8, m.z - side),
        Vec3::new(m.x + side, m.y + 0.8, m.z + side),
    )
}

/// The cheapest way to take a pickup that the player does not get to stand
/// at: from beside it, by jumping up to it, or in passing in a jump, a fall
/// or a throw. Gives the last place on the way there, and whether it ends in
/// the air.
fn take(level: &Level, f: &Field, g: &Graph, cost: &[f32], m: &Marker) -> Option<(u32, bool)> {
    let p = &level.player;
    let b = touch(p, m);
    // A little less than what counts, so a run gets there for sure.
    let (lo, hi) = (b.min.y + 0.15, b.max.y - 0.15);
    let side = p.radius + 0.4;
    let mid = Vec2::new(m.x, m.z);
    let pos = |n: u32| {
        let node = &g.nodes[n as usize];
        let c = f.center(node.ix, node.iz);
        Vec3::new(c.x, node.y, c.y)
    };
    // Nothing solid between the player and the pickup.
    let open = |at: Vec2| {
        let n = (at.distance(mid) / (f.cell * 0.5)).ceil().max(1.0);
        (0..=n as usize).all(|i| {
            let c = at.lerp(mid, i as f32 / n);
            let (ix, iz) = f.index_of(c.x, c.y);
            !f.blocked(ix, iz, m.y + 0.35, m.y + 0.45)
        })
    };
    let mut best: Option<(f32, u32, bool)> = None;
    let mut found = |c: f32, n: u32, air: bool| {
        if best.is_none_or(|(b, ..)| c < b) {
            best = Some((c, n, air));
        }
    };
    let reached = (0..g.nodes.len() as u32).filter(|&n| cost[n as usize].is_finite());
    for a in reached {
        let (at, c) = (pos(a), cost[a as usize]);
        let flat = Vec2::new(at.x, at.z);
        if flat.distance(mid) <= side && at.y <= hi && at.y + p.jump * 0.9 >= lo {
            let node = &g.nodes[a as usize];
            let need = (lo - at.y).max(0.0);
            // Room over the head to jump that high.
            let room = !f.blocked(
                node.ix as isize,
                node.iz as isize,
                at.y + p.step,
                at.y + need + p.height * 0.9,
            );
            if room && open(flat) {
                // Standing is better than jumping.
                let extra = if need > 0.0 { 1.0 } else { 0.0 };
                found(c + extra, a, need > 0.0);
            }
        }
        for l in &g.links[a as usize] {
            if l.via == Via::Ride {
                continue;
            }
            let to = pos(l.to);
            if l.via == Via::Walk && at.y - to.y <= p.step {
                continue;
            }
            let way = Vec2::new(to.x, to.z) - flat;
            let far = way.length();
            if far < 0.01 {
                continue;
            }
            let along = (mid - flat).dot(way / far).clamp(0.0, far);
            let near = flat + way / far * along;
            if near.distance(mid) > side {
                continue;
            }
            let touched = if l.via == Via::Walk {
                // Falling down an edge.
                to.y <= hi && at.y >= lo
            } else {
                let t = along / p.run;
                let y = at.y + p.jump_speed() * t - p.gravity * t * t / 2.0;
                (lo..=hi).contains(&y)
            };
            if touched && open(near) {
                found(c + l.cost + 1.0, a, true);
            }
        }
    }
    for (on, flight) in &g.flights {
        let c = cost[*on as usize];
        if !c.is_finite() {
            continue;
        }
        let hit = flight.iter().find(|(t, at)| {
            // Players steer in the air. This is less than they can.
            let steer = (0.1 * p.run * t * t).min(2.0);
            let flat = Vec2::new(at.x, at.z);
            flat.distance(mid) <= side + steer && (lo..=hi).contains(&at.y) && open(flat)
        });
        if let Some((t, _)) = hit {
            found(c + t, *on, true);
        }
    }
    best.map(|(_, n, air)| (n, air))
}

/// The way from `whence` to each of the markers named, for a trial run.
/// `None` for those it cannot reach.
pub fn routes_to(level: &Level, whence: Vec3, markers: &[&str]) -> Result<Vec<Option<Route>>> {
    let built = build(level);
    let p = level.player;
    let f = Field::new(level, &built).context("the level has nothing to stand on")?;
    let g = graph(level, &f);
    let under = |m: &Marker| node_under(&f, &g.nodes, &g.by_col, m.x, m.y, m.z, p.step);
    let Vec3 { x, y, z } = whence;
    let s = node_under(&f, &g.nodes, &g.by_col, x, y, z, p.step)
        .with_context(|| format!("the player fits on no floor at ({x:.1}, {y:.1}, {z:.1})"))?;
    let (cost, from) = spread(&g, Some(s), |_| 0.0);
    let pos = |n: u32| {
        let node = g.nodes[n as usize];
        let c = f.center(node.ix, node.iz);
        Vec3::new(c.x, node.y, c.y)
    };
    Ok(markers
        .iter()
        .map(|name| {
            let m = level.markers().find(|m| m.name == *name)?;
            if let Some(t) = under(m).filter(|t| cost[*t as usize].is_finite()) {
                return Some(route(&from, &pos, s, t, &p));
            }
            if m.marker != MarkerType::Pickup {
                return None;
            }
            let (t, air) = take(level, &f, &g, &cost, m)?;
            let mut way = route(&from, &pos, s, t, &p);
            if air {
                way.points.push([m.x, m.y, m.z]);
            }
            Some(way)
        })
        .collect())
}

/// How the player got to a place: from where, how, and what that cost.
type Came = Option<(u32, Via, f32)>;

/// The shortest ways from `start` to everywhere. `extra` is what a place
/// costs on top.
fn spread(g: &Graph, start: Option<u32>, extra: impl Fn(u32) -> f32) -> (Vec<f32>, Vec<Came>) {
    let mut cost = vec![f32::INFINITY; g.nodes.len()];
    let mut from: Vec<Came> = vec![None; g.nodes.len()];
    let mut heap = BinaryHeap::new();
    if let Some(s) = start {
        cost[s as usize] = 0.0;
        heap.push(Visit(0.0, s));
    }
    while let Some(Visit(c, n)) = heap.pop() {
        if c > cost[n as usize] {
            continue;
        }
        for l in &g.links[n as usize] {
            let nc = c + l.cost + g.penalty[l.to as usize] + extra(l.to);
            if nc < cost[l.to as usize] {
                cost[l.to as usize] = nc;
                from[l.to as usize] = Some((n, l.via, l.cost));
                heap.push(Visit(nc, l.to));
            }
        }
    }
    (cost, from)
}

fn reach(level: &Level, built: &Built, report: &mut Report) {
    let p = level.player;
    report.stats.rooms = level
        .pieces
        .iter()
        .filter(|p| matches!(p, Piece::Room(_)))
        .count();
    report.stats.floor_area = level
        .pieces
        .iter()
        .filter_map(|p| match p {
            Piece::Room(r) if r.floor => Some(r.w * r.d),
            _ => None,
        })
        .sum();
    let Some(f) = Field::new(level, built) else {
        return;
    };
    let g = graph(level, &f);
    report.cell = f.cell;
    let pos = |n: u32| {
        let node = g.nodes[n as usize];
        let c = f.center(node.ix, node.iz);
        Vec3::new(c.x, node.y, c.y)
    };

    let start_marker = level.start();
    let under = |x, y, z| node_under(&f, &g.nodes, &g.by_col, x, y, z, p.step);
    let start = start_marker.and_then(|m| under(m.x, m.y, m.z));
    if let (Some(m), None) = (start_marker, start) {
        report.problems.push(problem(
            Severity::Error,
            "marker",
            format!(
                "Player start {} is not on a floor the player fits on.",
                m.name
            ),
            Some(Vec3::new(m.x, m.y, m.z)),
            &[&m.name],
        ));
    }

    for &i in &g.lost_pads {
        if let Piece::JumpPad(pad) = &level.pieces[i] {
            report.problems.push(problem(
                Severity::Warning,
                "jump",
                format!(
                    "Jump pad {} throws the player where there is no floor to land on.",
                    pad.name
                ),
                Some(Vec3::new(pad.x, pad.y, pad.z)),
                &[&pad.name],
            ));
        }
    }

    // Shortest ways from the start.
    let (cost, from) = spread(&g, start, |_| 0.0);
    let reached = |n: u32| cost[n as usize].is_finite();
    report.cells = (0..g.nodes.len() as u32)
        .map(|n| (pos(n).to_array(), reached(n)))
        .collect();
    if start.is_some() && !g.nodes.is_empty() {
        let count = (0..g.nodes.len() as u32).filter(|&n| reached(n)).count();
        report.stats.reachable = count as f32 / g.nodes.len() as f32;
    }

    let stairs = advice::blocked_stairs(level, built, &mut report.problems);

    // Markers the player must reach.
    if let Some(s) = start {
        let map = advice::Map {
            level,
            built,
            f: &f,
            g: &g,
            cost: &cost,
            from: &from,
            start: s,
        };
        let mut lost = Vec::new();
        let mut goal = None;
        for m in level.markers() {
            if m.marker == MarkerType::Enemy {
                map.enemy(m, &mut report.problems);
            }
            if !m.marker.must_reach() {
                continue;
            }
            let at = Vec3::new(m.x, m.y, m.z);
            let target = under(m.x, m.y, m.z);
            match target {
                Some(t) if reached(t) => {
                    if m.marker == MarkerType::Goal && report.route.is_none() {
                        report.route = Some(route(&from, &pos, s, t, &p));
                        goal = Some(t);
                    }
                }
                _ if m.marker == MarkerType::Pickup && take(level, &f, &g, &cost, m).is_some() => {}
                _ => lost.push((m.name.as_str(), m.marker.name(), at)),
            }
        }
        map.cut_off(&lost, &stairs, &mut report.problems);
        if let Some(goal) = goal {
            map.falls(goal, &mut report.problems);
            if let Some(r) = &mut report.route {
                r.through = map.rooms_to(&from, goal);
            }
            report.other_route = map.other_way(goal);
        }
        map.traps(&mut report.problems);
        report.unreached = map.unreached();

        // Edges where the player can fall out of the level.
        let mut falls: std::collections::BTreeMap<usize, (usize, Vec3)> = Default::default();
        for (a, na) in g.nodes.iter().enumerate() {
            if !reached(a as u32) {
                continue;
            }
            for (dx, dz) in [(1isize, 0isize), (-1, 0), (0, 1), (0, -1)] {
                let (bx, bz) = (na.ix as isize + dx, na.iz as isize + dz);
                let empty = f
                    .col(bx, bz)
                    .is_none_or(|c| c.iter().all(|s| s.y1 > na.y + p.step));
                if empty {
                    let e = falls.entry(na.piece).or_insert((0, pos(a as u32)));
                    e.0 += 1;
                    break;
                }
            }
        }
        for (piece, (count, at)) in falls {
            let name = level.pieces[piece].name();
            report.problems.push(problem(
                Severity::Warning,
                "fall",
                format!(
                    "The player can fall off {name} with nothing below ({count} {} along its edge).",
                    if count == 1 { "place" } else { "places" }
                ),
                Some(at),
                &[name],
            ));
        }
    }
}

/// The straight way between two nodes crosses something that kills.
/// Something that is too high to step on stands in the way of a jump, which
/// goes over it.
fn over_something(f: &Field, a: &Node, b: &Node, hop: &Hop, p: &Player) -> bool {
    let high = a.y.max(b.y) + p.step;
    hop.path.iter().any(|&(dx, dz, _)| {
        let (ix, iz) = (a.ix as isize + dx, a.iz as isize + dz);
        f.blocked(ix, iz, high, a.y + p.jump)
    })
}

fn over_danger(f: &Field, a: &Node, b: &Node, height: f32) -> bool {
    if f.dangers.is_empty() {
        return false;
    }
    let (p, q) = (f.center(a.ix, a.iz), f.center(b.ix, b.iz));
    let n = (p.distance(q) / (f.cell * 0.5)).ceil().max(1.0) as usize;
    (0..=n).any(|i| {
        let at = p.lerp(q, i as f32 / n as f32);
        let (ix, iz) = f.index_of(at.x, at.y);
        f.burns(ix, iz, a.y.min(b.y), height)
    })
}

fn route(from: &[Came], pos: &dyn Fn(u32) -> Vec3, start: u32, goal: u32, p: &Player) -> Route {
    let mut path = vec![(goal, Via::Walk, 0.0)];
    let mut n = goal;
    while n != start {
        let Some((prev, via, cost)) = from[n as usize] else {
            break;
        };
        path.push((prev, via, cost));
        n = prev;
    }
    path.reverse();
    // path[i] = (node, how it goes on to path[i+1], what that costs)
    let mut points: Vec<Vec3> = Vec::new();
    let mut length = 0.0;
    let mut seconds = 0.0;
    let (mut jumps, mut rides) = (0, 0);
    let mut jumps_from = Vec::new();
    for w in path.windows(2) {
        let (a, b) = (pos(w[0].0), pos(w[1].0));
        let d = a.distance(b);
        length += d;
        match w[0].1 {
            Via::Walk => seconds += d / p.walk,
            Via::Jump => {
                jumps += 1;
                jumps_from.push(a.to_array());
                seconds += d / p.run;
            }
            Via::Ride => {
                rides += 1;
                seconds += w[0].2;
            }
        }
    }
    // Keep the corners of the way only.
    for (i, &(n, via, _)) in path.iter().enumerate() {
        let v = pos(n);
        // Both ends of a ride stay, wherever they are.
        let rode = i > 0 && path[i - 1].1 == Via::Ride;
        if points.len() >= 2 && via == Via::Walk && !rode && i + 1 < path.len() {
            let a = points[points.len() - 2];
            let b = points[points.len() - 1];
            let straight = (b - a).normalize_or_zero().dot((v - b).normalize_or_zero()) > 0.999;
            if straight {
                *points.last_mut().unwrap() = v;
                continue;
            }
        }
        points.push(v);
    }
    Route {
        points: points.iter().map(|v| v.to_array()).collect(),
        length,
        seconds,
        jumps,
        jumps_from,
        rides,
        through: Vec::new(),
    }
}

/// Places side by side from west to east, at one height, that the player can
/// all reach or all not: the middles of the first and the last.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Strip {
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub reached: bool,
}

/// Joins the places of [`Report::cells`] into strips. A large level has
/// hundreds of thousands of them, too many to draw one by one.
pub fn strips(cells: impl IntoIterator<Item = ([f32; 3], bool)>, size: f32) -> Vec<Strip> {
    let line = |p: &[f32; 3]| [p[1], p[2]].map(|v| (v * 1000.0).round() as i64);
    let mut cells: Vec<_> = cells.into_iter().collect();
    cells.sort_unstable_by(|(a, ra), (b, rb)| {
        let by_line = (ra, line(a)).cmp(&(rb, line(b)));
        by_line.then(a[0].total_cmp(&b[0]))
    });
    let mut out: Vec<Strip> = Vec::new();
    for (p, reached) in cells {
        if let Some(s) = out.last_mut()
            && s.reached == reached
            && line(&s.to) == line(&p)
            && p[0] - s.to[0] < size * 1.01
        {
            s.to = p;
            continue;
        }
        out.push(Strip {
            from: p,
            to: p,
            reached,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn places_side_by_side_become_one_strip() {
        let at = |x: f32, y: f32, z: f32, ok| ([x, y, z], ok);
        let cells = [
            at(0.5, 0.0, 0.0, true),
            at(0.25, 0.0, 0.0, true),
            // Seen twice, then a gap, another height, another row.
            at(0.25, 0.0, 0.0, true),
            at(1.0, 0.0, 0.0, true),
            at(0.75, 1.0, 0.0, true),
            at(0.75, 0.0, 0.25, true),
            // One the player can not reach.
            at(0.75, 0.0, 0.0, false),
        ];
        let got = strips(cells, 0.25);
        assert_eq!(got.len(), 5, "{got:?}");
        let long = got.iter().find(|s| s.from[0] == 0.25).unwrap();
        assert_eq!(long.to, [0.5, 0.0, 0.0]);
        assert_eq!(got.iter().filter(|s| !s.reached).count(), 1);
    }

    use super::*;
    use crate::level::{Block, Cut, Dir, Opening, Preset, Room, Stairs};

    fn base() -> Level {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(Piece::Room(Room {
            name: "a".into(),
            w: 8.0,
            d: 8.0,
            ..Room::default()
        }));
        l.pieces
            .push(marker("start", MarkerType::Start, 0.0, 0.0, 0.0));
        l
    }

    fn at_start(l: &Level) -> Vec3 {
        let m = l.start().unwrap();
        Vec3::new(m.x, m.y, m.z)
    }

    fn marker(name: &str, t: MarkerType, x: f32, y: f32, z: f32) -> Piece {
        Piece::Marker(Marker {
            name: name.into(),
            marker: t,
            x,
            y,
            z,
            ..Marker::default()
        })
    }

    fn reach_errors(l: &Level) -> Vec<String> {
        check(l)
            .problems
            .into_iter()
            .filter(|p| p.check == "reach")
            .map(|p| p.message)
            .collect()
    }

    #[test]
    fn a_goal_in_the_same_room_is_reached() {
        let mut l = base();
        l.pieces
            .push(marker("goal", MarkerType::Goal, 3.0, 0.0, 3.0));
        let r = check(&l);
        assert!(reach_errors(&l).is_empty(), "{:?}", r.problems);
        let route = r.route.unwrap();
        assert!(route.length > 3.5 && route.length < 6.0, "{}", route.length);
    }

    #[test]
    fn a_closed_room_next_door_is_not_reached_until_a_door_is_cut() {
        let mut l = base();
        l.pieces.push(Piece::Room(Room {
            name: "b".into(),
            x: 8.0,
            ..Room::default()
        }));
        l.pieces
            .push(marker("goal", MarkerType::Goal, 8.0, 0.0, 0.0));
        assert_eq!(reach_errors(&l).len(), 1);
        l.pieces.push(Piece::Opening(Opening {
            name: "door".into(),
            room: "b".into(),
            side: Dir::West,
            ..Opening::default()
        }));
        assert!(reach_errors(&l).is_empty(), "{:?}", reach_errors(&l));
    }

    #[test]
    fn a_narrow_door_blocks_the_way() {
        let mut l = base();
        l.pieces.push(Piece::Room(Room {
            name: "b".into(),
            x: 8.0,
            ..Room::default()
        }));
        l.pieces
            .push(marker("goal", MarkerType::Goal, 8.0, 0.0, 0.0));
        l.pieces.push(Piece::Opening(Opening {
            name: "door".into(),
            room: "b".into(),
            side: Dir::West,
            width: 0.4,
            ..Opening::default()
        }));
        let r = check(&l);
        assert!(r.problems.iter().any(|p| p.check == "fit"));
        assert_eq!(reach_errors(&l).len(), 1);
    }

    #[test]
    fn stairs_lead_up_to_a_platform_but_a_wall_of_the_same_height_does_not() {
        let mut l = base();
        // A platform 2.5 m up in the corner, too high to jump onto.
        l.pieces.push(Piece::Block(Block {
            name: "platform".into(),
            x: 2.0,
            z: -2.0,
            w: 3.0,
            d: 3.0,
            h: 2.5,
            ..Block::default()
        }));
        l.pieces
            .push(marker("goal", MarkerType::Goal, 2.0, 2.5, -2.0));
        assert_eq!(reach_errors(&l).len(), 1, "{:?}", check(&l).problems);
        // Stairs up its west side, climbing north... set them south of it,
        // climbing north onto it.
        l.pieces.push(Piece::Stairs(Stairs {
            name: "stairs".into(),
            x: 2.0,
            z: 1.5,
            w: 1.5,
            d: 4.0,
            h: 2.5,
            up: Dir::North,
            ..Stairs::default()
        }));
        assert!(reach_errors(&l).is_empty(), "{:?}", reach_errors(&l));
    }

    #[test]
    fn a_gap_wider_than_the_jump_is_reported_and_a_narrower_one_is_not() {
        let jump = Player::preset(Preset::Fps).jump_distance();
        for (gap, ok) in [(2.0, true), (jump + 1.5, false)] {
            let mut l = Level::new("t", Preset::Fps);
            let plat = |name: &str, x: f32| {
                Piece::Room(Room {
                    name: name.into(),
                    x,
                    w: 6.0,
                    d: 4.0,
                    walls: false,
                    ..Room::default()
                })
            };
            l.pieces.push(plat("a", 0.0));
            l.pieces.push(plat("b", 6.0 + gap));
            l.pieces
                .push(marker("start", MarkerType::Start, 0.0, 0.0, 0.0));
            l.pieces
                .push(marker("goal", MarkerType::Goal, 6.0 + gap, 0.0, 0.0));
            let errors = reach_errors(&l);
            assert_eq!(errors.is_empty(), ok, "gap {gap}: {errors:?}");
            if ok {
                assert!(check(&l).route.unwrap().jumps >= 1);
            }
        }
    }

    use Player;

    #[test]
    fn falling_off_an_open_platform_is_a_warning() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(Piece::Room(Room {
            name: "p".into(),
            walls: false,
            ..Room::default()
        }));
        l.pieces
            .push(marker("start", MarkerType::Start, 0.0, 0.0, 0.0));
        let r = check(&l);
        assert!(r.problems.iter().any(|p| p.check == "fall"));
    }

    #[test]
    fn the_route_keeps_a_body_width_away_from_danger() {
        let mut l = base();
        l.pieces.push(Piece::Block(Block {
            name: "lava".into(),
            w: 4.0,
            d: 4.0,
            h: 0.1,
            role: Role::Danger,
            ..Block::default()
        }));
        for (name, kind, x) in [
            ("start", MarkerType::Start, -3.5),
            ("goal", MarkerType::Goal, 3.5),
        ] {
            l.pieces.retain(|p| p.name() != name);
            l.pieces.push(marker(name, kind, x, 0.0, 0.0));
        }
        let route = check(&l).route.unwrap();
        let away = 2.0 + l.player.radius;
        for w in route.points.windows(2) {
            let (a, b) = (Vec3::from(w[0]), Vec3::from(w[1]));
            for k in 0..=20 {
                let p = a.lerp(b, k as f32 / 20.0);
                assert!(
                    p.x.abs() > away || p.z.abs() > away,
                    "{p} in {:?}",
                    route.points
                );
            }
        }
    }

    #[test]
    fn a_shelf_on_a_wall_does_not_float() {
        let mut l = base();
        for (name, y) in [("wall", 0.0), ("shelf", 2.0)] {
            l.pieces.push(Piece::Block(Block {
                name: name.into(),
                x: if name == "wall" { 0.0 } else { 0.75 },
                y,
                w: if name == "wall" { 0.5 } else { 1.0 },
                h: if name == "wall" { 3.0 } else { 0.1 },
                d: 1.0,
                ..Block::default()
            }));
        }
        assert!(!check(&l).problems.iter().any(|p| p.check == "floating"));
    }

    #[test]
    fn a_block_in_the_air_floats_and_a_marker_in_a_wall_is_stuck() {
        let mut l = base();
        l.pieces.push(Piece::Block(Block {
            name: "cloud".into(),
            y: 3.0,
            ..Block::default()
        }));
        l.pieces
            .push(marker("enemy", MarkerType::Enemy, 4.0, 0.0, 0.0));
        let r = check(&l);
        assert!(r.problems.iter().any(|p| p.check == "floating"));
        assert!(
            r.problems
                .iter()
                .any(|p| p.check == "marker" && p.pieces.contains(&"enemy".to_string()))
        );
    }

    #[test]
    fn the_floor_over_a_ceiling_is_a_place_to_stand() {
        let mut l = Level::new("two floors", Preset::Fps);
        for (name, y) in [("down", 0.0), ("up", 3.7)] {
            l.pieces.push(Piece::Room(Room {
                name: name.into(),
                y,
                w: 12.0,
                d: 10.0,
                ceiling: name == "down",
                ..Room::default()
            }));
        }
        l.pieces.push(Piece::Stairs(Stairs {
            name: "stairs".into(),
            x: -4.0,
            w: 2.0,
            d: 6.0,
            h: 3.7,
            ..Stairs::default()
        }));
        l.pieces.push(Piece::Cut(Cut {
            name: "well".into(),
            x: -4.0,
            y: 3.3,
            w: 2.0,
            d: 6.0,
            h: 0.6,
            ..Cut::default()
        }));
        l.pieces
            .push(marker("start", MarkerType::Start, 3.0, 0.0, 3.0));
        l.pieces
            .push(marker("goal", MarkerType::Goal, 3.0, 3.7, 3.0));
        assert_eq!(reach_errors(&l), Vec::<String>::new());
    }

    #[test]
    fn a_pickup_in_the_air_is_taken_by_jumping_unless_it_hangs_too_high() {
        let mut l = base();
        let p = l.player;
        let high = p.jump + 0.5;
        l.pieces
            .push(marker("gem", MarkerType::Pickup, 2.0, high, 2.0));
        assert_eq!(reach_errors(&l), Vec::<String>::new());
        let route = routes_to(&l, at_start(&l), &["gem"])
            .unwrap()
            .remove(0)
            .unwrap();
        assert!((route.points.last().unwrap()[1] - high).abs() < 0.01);
        l.pieces.pop();
        let high = p.jump + p.height + 1.0;
        l.pieces
            .push(marker("gem", MarkerType::Pickup, 2.0, high, 2.0));
        assert_eq!(reach_errors(&l).len(), 1);
    }

    #[test]
    fn the_player_walks_up_steps_nobody_sees() {
        let mut l = base();
        let block = |name: &str, x: f32, h: f32, w: f32, role: Role| {
            Piece::Block(Block {
                name: name.into(),
                x,
                w,
                d: 2.0,
                h,
                role,
                ..Block::default()
            })
        };
        let step = l.player.step * 0.9;
        let top = step * 8.0;
        assert!(top > l.player.jump + l.player.step);
        l.pieces.push(block("shelf", 3.3, top, 1.0, Role::Floor));
        l.pieces
            .push(marker("goal", MarkerType::Goal, 3.3, top, 0.0));
        assert_eq!(reach_errors(&l).len(), 1);
        for i in 1..8 {
            let (h, x) = (step * i as f32, 2.8 - 0.4 * (8 - i) as f32 + 0.2);
            let name = format!("step{i}");
            l.pieces.push(block(&name, x, h, 0.4, Role::Blocker));
        }
        l.pieces.retain(|p| p.name() != "start");
        l.pieces
            .push(marker("start", MarkerType::Start, -2.0, 0.0, 0.0));
        assert_eq!(reach_errors(&l), Vec::<String>::new());
    }

    #[test]
    fn a_lift_is_a_way_to_the_floors_between_its_ends() {
        let mut l = base();
        l.pieces.push(Piece::Lift(Lift {
            name: "lift".into(),
            x: 2.0,
            to_x: 2.0,
            to_y: 12.0,
            ..Lift::default()
        }));
        l.pieces.push(Piece::Block(Block {
            name: "landing".into(),
            x: 2.1 + Lift::default().w / 2.0 + 2.0,
            y: 6.0,
            w: 4.0,
            d: 2.0,
            h: 0.25,
            role: Role::Floor,
            ..Block::default()
        }));
        l.pieces
            .push(marker("goal", MarkerType::Goal, 5.5, 6.25, 0.0));
        assert_eq!(reach_errors(&l), Vec::<String>::new());
    }

    #[test]
    fn a_cut_that_starts_level_with_a_ceiling_goes_right_through() {
        let room = |name: &str, y: f32, h: f32| {
            Piece::Room(Room {
                name: name.into(),
                y,
                w: 12.0,
                d: 12.0,
                h,
                ceiling: true,
                ..Room::default()
            })
        };
        let mut l = Level::new("t", Preset::Fps);
        // -6 + 5.6 is not quite -0.4.
        l.pieces.push(room("low", -6.0, 5.6));
        l.pieces.push(room("up", 0.0, 4.0));
        l.pieces.push(Piece::Stairs(Stairs {
            name: "s".into(),
            x: 4.0,
            y: -6.0,
            w: 2.5,
            d: 8.0,
            h: 6.0,
            up: Dir::North,
            ..Stairs::default()
        }));
        l.pieces.push(Piece::Cut(Cut {
            name: "hole".into(),
            x: 4.0,
            y: -0.4,
            w: 2.5,
            d: 8.0,
            h: 0.6,
            ..Cut::default()
        }));
        l.pieces
            .push(marker("start", MarkerType::Start, -4.0, -6.0, 4.0));
        l.pieces
            .push(marker("goal", MarkerType::Goal, -4.0, 0.0, -4.0));
        assert!(reach_errors(&l).is_empty(), "{:?}", reach_errors(&l));
    }

    #[test]
    fn a_thin_wall_is_in_the_way_wherever_it_stands() {
        for z in 0..8 {
            let z = z as f32 / 16.0;
            let mut l = Level::new("t", Preset::Fps);
            l.pieces.push(Piece::Room(Room {
                name: "a".into(),
                w: 8.0,
                d: 12.0,
                ..Room::default()
            }));
            l.pieces.push(Piece::Block(Block {
                name: "wall".into(),
                z,
                w: 7.8,
                h: 3.0,
                d: 0.05,
                ..Block::default()
            }));
            l.pieces
                .push(marker("start", MarkerType::Start, 0.0, 0.0, 4.0));
            l.pieces
                .push(marker("goal", MarkerType::Goal, 0.0, 0.0, -4.0));
            assert_eq!(reach_errors(&l).len(), 1, "wall at {z}");
        }
    }

    #[test]
    fn a_route_goes_around_a_rail_and_says_where_it_jumps() {
        let mut l = Level::new("t", Preset::Fps);
        let all = r#"[{"op":"add","piece":{"kind":"room","name":"hall","w":12,"d":10}},
            {"op":"add","piece":{"kind":"marker","marker":"start","x":-3}},
            {"op":"add","piece":{"kind":"marker","marker":"goal","x":3}},
            {"op":"add","piece":{"kind":"block","name":"rail","w":0.1,"d":6,"h":1,"role":"wall"}}]"#;
        crate::command::apply_all(&mut l, &crate::command::parse(all).unwrap()).unwrap();
        let r = check(&l).route.unwrap();
        assert_eq!(r.jumps, 0, "around it is a few steps more: {r:?}");
        // From wall to wall there is no way around.
        let wide = r#"{"op":"set","name":"rail","fields":{"d":10}}"#;
        crate::command::apply_all(&mut l, &crate::command::parse(wide).unwrap()).unwrap();
        let r = check(&l).route.unwrap();
        assert_eq!((r.jumps, r.jumps_from.len()), (1, 1), "{r:?}");
        assert!(
            r.jumps_from[0][0] < 0.0 && r.jumps_from[0][0] > -3.0,
            "{r:?}"
        );
    }

    #[test]
    fn many_problems_alike_are_folded_but_all_counted() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(Piece::Room(Room {
            name: "hall".into(),
            w: 60.0,
            ..Room::default()
        }));
        for i in 0..25 {
            l.pieces.push(Piece::Block(Block {
                name: format!("b{i}"),
                x: i as f32 * 2.0 - 25.0,
                y: 20.0,
                ..Block::default()
            }));
        }
        let floating = |r: &Report| r.problems.iter().filter(|p| p.check == "floating").count();
        let (short, long) = (check(&l), check_each(&l));
        assert_eq!((floating(&short), floating(&long)), (4, 25));
        assert_eq!(short.warnings(), long.warnings());
    }

    #[test]
    fn a_crate_under_a_low_ceiling_is_no_trap() {
        for x in [0.0, 0.1, 0.2] {
            let mut l = Level::new("t", Preset::Fps);
            let all = format!(
                r#"[{{"op":"add","piece":{{"kind":"room","name":"r","w":8,"d":8,"h":3.6,"ceiling":true}}}},
                {{"op":"add","piece":{{"kind":"marker","marker":"start","x":-3,"z":3}}}},
                {{"op":"add","piece":{{"kind":"marker","marker":"goal","x":3,"z":3}}}},
                {{"op":"add","piece":{{"kind":"block","name":"crate","x":{x},"z":-0.6,"w":1.6,"d":1.2,"h":1}}}}]"#
            );
            crate::command::apply_all(&mut l, &crate::command::parse(&all).unwrap()).unwrap();
            let r = check(&l);
            assert!(r.problems.is_empty(), "at {x}: {:?}", r.problems);
        }
    }
}

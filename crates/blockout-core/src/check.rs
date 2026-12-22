//! The checks: whether the player can get everywhere they should, and the
//! design mistakes that are easy to miss (gaps too wide, doors too narrow,
//! pieces floating in the air).
//!
//! Reach works on a map of the floor: the level is cut into columns a
//! quarter metre wide, each column lists the solid spans in it, and the
//! tops a player fits on become places to stand. From the player start it
//! spreads out by walking, stepping up, dropping down and jumping, with the
//! player's own sizes.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use glam::{Vec2, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::geom::{Aabb, Built, Part, build, opening_box};
use crate::level::{Level, MarkerType, Piece};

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
        self.problems.iter().filter(|p| p.severity == s).count()
    }
}

/// The farthest drop the reach check follows.
const MAX_DROP: f32 = 30.0;
/// Jumps down are followed this far below the take-off.
const MAX_JUMP_DROP: f32 = 6.0;

/// Runs every check.
pub fn check(level: &Level) -> Report {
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
    reach(level, &built, &mut report);
    report.problems.sort_by_key(|p| p.severity);
    report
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

    // Floating pieces: nothing under a block, ramp, stairs or pillar that
    // does not start at the ground (y = 0).
    for (i, piece) in level.pieces.iter().enumerate() {
        if !matches!(
            piece,
            Piece::Block(_) | Piece::Ramp(_) | Piece::Stairs(_) | Piece::Pillar(_)
        ) {
            continue;
        }
        let Some(pos) = piece.position() else {
            continue;
        };
        let bottom = pos[1];
        if bottom.abs() < 0.01 {
            continue;
        }
        let mine: Vec<Aabb> = built
            .solids
            .iter()
            .filter(|s| s.piece == i)
            .map(|s| s.shape.bounds())
            .collect();
        let supported = built.solids.iter().any(|s| {
            if s.piece == i {
                return false;
            }
            let b = s.shape.bounds();
            b.min.y < bottom + 0.05
                && b.max.y > bottom - 0.05
                && mine.iter().any(|m| m.overlaps_xz(&b))
        });
        if !supported {
            out.push(problem(
                Severity::Warning,
                "floating",
                format!(
                    "{} {} floats: nothing is under it at {:.2} m.",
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
            format!("The level has {starts} player starts: the first one is used."),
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
        // A shape covers a column when it reaches into the middle 60% of it.
        let half = cell * 0.3;
        for s in &built.solids {
            if !s.role.collides() {
                continue;
            }
            let sb = s.shape.bounds();
            let standable = s.role.standable() && s.shape.slope() <= level.player.slope;
            let ix0 = (((sb.min.x - origin.x) / cell).floor() as isize).max(0) as usize;
            let iz0 = (((sb.min.z - origin.y) / cell).floor() as isize).max(0) as usize;
            let ix1 = (((sb.max.x - origin.x) / cell).ceil() as usize).min(nx - 1);
            let iz1 = (((sb.max.z - origin.y) / cell).ceil() as usize).min(nz - 1);
            for iz in iz0..=iz1 {
                for ix in ix0..=ix1 {
                    let c = origin + Vec2::new(ix as f32 + 0.5, iz as f32 + 0.5) * cell;
                    if let Some(top) = s.shape.top_over(c.x, c.y, half) {
                        cols[iz * nx + ix].push(Span {
                            y0: sb.min.y,
                            y1: top,
                            standable,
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

#[derive(Debug, Clone, Copy)]
struct Link {
    to: u32,
    cost: f32,
    jump: bool,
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
}

fn graph(level: &Level, f: &Field) -> Graph {
    let p = &level.player;
    let mut nodes = Vec::new();
    let mut by_col: Vec<Vec<u32>> = vec![Vec::new(); f.nx * f.nz];
    // Columns around a node the player's body takes up.
    let reach = (p.radius / f.cell).ceil() as isize;
    let mut around = Vec::new();
    for dz in -reach..=reach {
        for dx in -reach..=reach {
            let d = Vec2::new(dx as f32, dz as f32).length() * f.cell;
            if (dx, dz) != (0, 0) && d <= p.radius + f.cell * 0.25 {
                around.push((dx, dz));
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
                let body = around.iter().any(|&(dx, dz)| {
                    f.blocked(
                        ix as isize + dx,
                        iz as isize + dz,
                        s.y1 + p.step,
                        s.y1 + p.height,
                    )
                });
                if body {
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
                            jump: false,
                        });
                    } else if dy < 0.0 && -dy <= MAX_DROP {
                        // Step off: room to pass over the lower floor.
                        if headroom(nb) >= na.y + p.height {
                            links[a].push(Link {
                                to: b,
                                cost: dist / p.walk + (2.0 * -dy / p.gravity).sqrt(),
                                jump: false,
                            });
                        }
                    } else if dy > 0.0 && dy <= p.jump {
                        // Jump straight up onto something next to you.
                        if headroom(na) >= nb.y + p.height * 0.5 {
                            links[a].push(Link {
                                to: b,
                                cost: dist / p.walk + 2.0 * p.jump_speed() / p.gravity,
                                jump: true,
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
                continue;
            }
            let link = Link {
                to: b,
                cost: hop.d / p.run + 2.0 * p.jump_speed() / p.gravity,
                jump: true,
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
            if !l.jump && dist[l.to as usize] == u32::MAX {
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
}

/// Every jump the player could make on this grid, however far down it goes.
fn hops(p: &crate::level::Player, cell: f32) -> Vec<Hop> {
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
            out.push(Hop { dx, dz, d, path });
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
    let apex = (a.y + p.jump - a.y.max(b.y)).max(0.0) * 0.8;
    hop.path.iter().all(|&(dx, dz, t)| {
        let feet = a.y + (b.y - a.y) * t + apex * 4.0 * t * (1.0 - t);
        !f.blocked(
            a.ix as isize + dx,
            a.iz as isize + dz,
            feet + 0.05,
            feet + p.height * 0.9,
        )
    })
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
fn node_under(f: &Field, g: &Graph, x: f32, y: f32, z: f32, step: f32) -> Option<u32> {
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
                for &n in &g.by_col[cz as usize * f.nx + cx as usize] {
                    let ny = g.nodes[n as usize].y;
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
    let start = start_marker.and_then(|m| node_under(&f, &g, m.x, m.y, m.z, p.step));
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

    // Shortest ways from the start.
    let mut cost = vec![f32::INFINITY; g.nodes.len()];
    let mut from: Vec<Option<(u32, bool)>> = vec![None; g.nodes.len()];
    if let Some(s) = start {
        let mut heap = BinaryHeap::new();
        cost[s as usize] = 0.0;
        heap.push(Visit(0.0, s));
        while let Some(Visit(c, n)) = heap.pop() {
            if c > cost[n as usize] {
                continue;
            }
            for l in &g.links[n as usize] {
                let nc = c + l.cost + g.penalty[l.to as usize];
                if nc < cost[l.to as usize] {
                    cost[l.to as usize] = nc;
                    from[l.to as usize] = Some((n, l.jump));
                    heap.push(Visit(nc, l.to));
                }
            }
        }
    }
    let reached = |n: u32| cost[n as usize].is_finite();
    report.cells = (0..g.nodes.len() as u32)
        .map(|n| (pos(n).to_array(), reached(n)))
        .collect();
    if start.is_some() && !g.nodes.is_empty() {
        let count = (0..g.nodes.len() as u32).filter(|&n| reached(n)).count();
        report.stats.reachable = count as f32 / g.nodes.len() as f32;
    }

    // Markers the player must reach.
    if let Some(s) = start {
        for m in level.markers() {
            if !m.marker.must_reach() {
                continue;
            }
            let at = Vec3::new(m.x, m.y, m.z);
            let target = node_under(&f, &g, m.x, m.y, m.z, p.step);
            match target {
                Some(t) if reached(t) => {
                    if m.marker == MarkerType::Goal && report.route.is_none() {
                        report.route = Some(route(&g, &from, &pos, s, t, &p));
                    }
                }
                Some(_) | None => {
                    // Where the player gets closest.
                    let closest =
                        (0..g.nodes.len() as u32)
                            .filter(|&n| reached(n))
                            .min_by(|&a, &b| {
                                let da = (pos(a) - at) * Vec3::new(1.0, 0.5, 1.0);
                                let db = (pos(b) - at) * Vec3::new(1.0, 0.5, 1.0);
                                da.length().total_cmp(&db.length())
                            });
                    let hint = closest.map(|c| {
                        let d = pos(c) - at;
                        let flat = Vec2::new(d.x, d.z).length();
                        let up = -d.y;
                        let mut s = format!(" The closest the player gets is {flat:.1} m away",);
                        if up > p.step {
                            s += &format!(" and {up:.1} m lower");
                        } else if up < -p.step {
                            s += &format!(" and {:.1} m higher", -up);
                        }
                        s += &format!(", on {}.", level.pieces[g.nodes[c as usize].piece].name());
                        s
                    });
                    let why = if target.is_none() {
                        " It is not on a floor the player fits on."
                    } else {
                        ""
                    };
                    report.problems.push(problem(
                        Severity::Error,
                        "reach",
                        format!(
                            "The player cannot reach {} {}.{why}{}",
                            m.marker.name(),
                            m.name,
                            hint.unwrap_or_default()
                        ),
                        Some(closest.map_or(at, pos)),
                        &[&m.name],
                    ));
                }
            }
        }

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

fn route(
    g: &Graph,
    from: &[Option<(u32, bool)>],
    pos: &dyn Fn(u32) -> Vec3,
    start: u32,
    goal: u32,
    p: &crate::level::Player,
) -> Route {
    let mut path = vec![(goal, false)];
    let mut n = goal;
    while n != start {
        let Some((prev, jump)) = from[n as usize] else {
            break;
        };
        path.push((prev, jump));
        n = prev;
    }
    path.reverse();
    // path[i] = (node, the link into path[i+1] is a jump)
    let mut points: Vec<Vec3> = Vec::new();
    let mut length = 0.0;
    let mut seconds = 0.0;
    let mut jumps = 0;
    for w in path.windows(2) {
        let (a, b) = (pos(w[0].0), pos(w[1].0));
        let d = a.distance(b);
        length += d;
        let jump = w[0].1;
        if jump {
            jumps += 1;
            seconds += d / p.run;
        } else {
            seconds += d / p.walk;
        }
    }
    let _ = g;
    // Keep the corners of the way only.
    for (i, &(n, jump)) in path.iter().enumerate() {
        let v = pos(n);
        if points.len() >= 2 && !jump && i + 1 < path.len() {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::{Block, Cut, Dir, Marker, Opening, Preset, Room, Stairs};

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

    use crate::level::Player;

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
}

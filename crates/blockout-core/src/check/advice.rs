//! What the reach map tells beyond "reached" and "not reached": places with
//! no way out, stairs that run into a ceiling, why somewhere is cut off,
//! long falls on the way to the goal, and rooms without light.

use std::collections::VecDeque;

use glam::{Vec2, Vec3};

use super::{Came, Field, Graph, Problem, Route, Severity, Unreached, Via, node_under, problem};
use crate::geom::{Aabb, Built, Part, SLAB, Shape};
use crate::level::{Dir, Level, Marker, MarkerType, Piece, Role, Room};
use crate::light::{Lights, gives_light};

/// Places without a way out smaller than this are left out, in square
/// metres: cracks between pieces, not pits.
const LEAST_PIT: f32 = 0.5;
/// A fall on the way to the goal is worth a word from here on, in metres.
const LONG_FALL: f32 = 4.0;
/// How far around a cut-off place to look for what cuts it off, in metres.
const LOOK_AROUND: f32 = 12.0;

/// The reach map with what is needed to read it.
pub(super) struct Map<'a> {
    pub level: &'a Level,
    pub built: &'a Built,
    pub f: &'a Field,
    pub g: &'a Graph,
    /// How long the way from the start is. Infinite: there is none.
    pub cost: &'a [f32],
    pub from: &'a [Came],
    pub start: u32,
}

/// Stairs or a ramp with something over them.
pub(super) struct Blocked {
    piece: usize,
    /// The middle of the high end.
    top: Vec3,
    by: String,
}

impl Map<'_> {
    pub fn pos(&self, n: u32) -> Vec3 {
        let node = &self.g.nodes[n as usize];
        let c = self.f.center(node.ix, node.iz);
        Vec3::new(c.x, node.y, c.y)
    }

    fn reached(&self, n: u32) -> bool {
        self.cost[n as usize].is_finite()
    }

    fn piece_at(&self, n: u32) -> &str {
        self.level.pieces[self.g.nodes[n as usize].piece].name()
    }

    fn under(&self, p: Vec3) -> Option<u32> {
        let step = self.level.player.step;
        node_under(self.f, &self.g.nodes, &self.g.by_col, p.x, p.y, p.z, step)
    }

    /// The nodes in square metres.
    fn area(&self, nodes: usize) -> f32 {
        nodes as f32 * self.f.cell * self.f.cell
    }

    /// Everywhere to walk to from `n` without a fall or a jump, among the
    /// places `of` lets in that are not `seen` yet.
    fn around(&self, n: u32, seen: &mut [bool], of: impl Fn(u32) -> bool) -> Vec<u32> {
        let step = self.level.player.step;
        seen[n as usize] = true;
        let mut out = vec![n];
        let mut i = 0;
        while let Some(&a) = out.get(i) {
            i += 1;
            let y = self.g.nodes[a as usize].y;
            for l in &self.g.links[a as usize] {
                let level_with = (self.g.nodes[l.to as usize].y - y).abs() <= step;
                if l.via == Via::Walk && level_with && !seen[l.to as usize] && of(l.to) {
                    seen[l.to as usize] = true;
                    out.push(l.to);
                }
            }
        }
        out
    }

    /// The largest places the player does not get to.
    pub fn unreached(&self) -> Vec<Unreached> {
        let mut seen = vec![false; self.g.nodes.len()];
        let mut all = Vec::new();
        for n in 0..self.g.nodes.len() as u32 {
            if !seen[n as usize] && !self.reached(n) {
                let area = self.around(n, &mut seen, |n| !self.reached(n));
                all.push((n, area.len()));
            }
        }
        all.sort_by_key(|(_, size)| std::cmp::Reverse(*size));
        all.truncate(3);
        all.into_iter()
            .map(|(n, size)| Unreached {
                at: self.pos(n).to_array(),
                area: self.area(size),
                piece: self.piece_at(n).to_string(),
            })
            .filter(|u| u.area >= LEAST_PIT)
            .collect()
    }

    /// An enemy may stand where the player does not get to, to shoot from
    /// there. Often it is a mistake.
    pub fn enemy(&self, m: &Marker, out: &mut Vec<Problem>) {
        let at = Vec3::new(m.x, m.y, m.z);
        let why = match self.under(at) {
            Some(n) if self.reached(n) => return,
            Some(n) => format!("The player cannot get to it, on {}", self.piece_at(n)),
            None => "It is not on a floor".into(),
        };
        let message = format!(
            "Enemy {}: {why}. Fine if it shoots from there or flies.",
            m.name
        );
        out.push(problem(
            Severity::Info,
            "reach",
            message,
            Some(at),
            &[&m.name],
        ));
    }

    /// Places the player gets into and not out of again: neither to the goal
    /// nor, in a level without one, back to the start.
    pub fn traps(&self, out: &mut Vec<Problem>) {
        let count = self.g.nodes.len();
        let goals: Vec<u32> = self
            .level
            .markers()
            .filter(|m| m.marker == MarkerType::Goal)
            .filter_map(|m| self.under(Vec3::new(m.x, m.y, m.z)))
            .filter(|&n| self.reached(n))
            .collect();
        let (home, whence) = match goals.is_empty() {
            true => (vec![self.start], "back to the start"),
            false => (goals, "to the goal"),
        };
        // Every link backward: where each place can be come to from.
        let mut first = vec![0u32; count + 1];
        let links = || {
            (0..count as u32)
                .filter(|&a| self.reached(a))
                .flat_map(|a| self.g.links[a as usize].iter().map(move |l| (a, l)))
        };
        for (_, l) in links() {
            first[l.to as usize + 1] += 1;
        }
        for i in 0..count {
            first[i + 1] += first[i];
        }
        let mut next = first.clone();
        let mut back = vec![0u32; first[count] as usize];
        for (a, l) in links() {
            let at = &mut next[l.to as usize];
            back[*at as usize] = a;
            *at += 1;
        }
        let come_from = |n: u32| &back[first[n as usize] as usize..first[n as usize + 1] as usize];
        let mut good = vec![false; count];
        let mut todo = home;
        for &n in &todo {
            good[n as usize] = true;
        }
        while let Some(n) = todo.pop() {
            for &a in come_from(n) {
                if !std::mem::replace(&mut good[a as usize], true) {
                    todo.push(a);
                }
            }
        }

        let water: Vec<&Shape> = self
            .built
            .solids
            .iter()
            .filter(|s| s.role == Role::Water)
            .map(|s| &s.shape)
            .collect();
        let mut seen = vec![false; count];
        for n in 0..count as u32 {
            if seen[n as usize] || good[n as usize] || !self.reached(n) {
                continue;
            }
            let area = self.around(n, &mut seen, |n| !good[n as usize] && self.reached(n));
            if self.area(area.len()) < LEAST_PIT {
                continue;
            }
            // Only where the player comes in from outside.
            let Some((from, to)) = area.iter().find_map(|&n| {
                let from = come_from(n).iter().find(|&&a| good[a as usize])?;
                Some((*from, n))
            }) else {
                continue;
            };
            // Players swim out of water, which this map knows nothing of.
            let wet = area.iter().step_by(area.len().div_ceil(8)).any(|&n| {
                let chest = self.pos(n) + Vec3::Y * self.level.player.height * 0.5;
                water.iter().any(|w| w.contains(chest))
            });
            if wet {
                continue;
            }
            let at = self.pos(to);
            let ride = self.level.pieces.iter().find(|p| {
                matches!(p, Piece::Teleporter(t)
                    if Vec3::new(t.to_x, t.to_y, t.to_z).distance(at) < 1.0)
                    && self.pos(from).distance(at) > 1.0
            });
            let floor = self.piece_at(to);
            let size = self.area(area.len()).max(1.0);
            let message = match ride {
                Some(t) => format!(
                    "Teleporter {} comes out on {floor}, and there is no way from there {whence}. \
                     Add a door, a way up or another teleporter there.",
                    t.name()
                ),
                None => format!(
                    "The player can get onto {floor} at y {:.1} ({size:.0} m² to stand on) from {}, \
                     and there is no way from there {whence}. Add stairs, a ramp or a lift, or make \
                     it a danger if falling in ends the run.",
                    at.y,
                    self.piece_at(from),
                ),
            };
            let mut names = vec![floor];
            names.extend(ride.map(|t| t.name()));
            out.push(problem(
                Severity::Warning,
                "trap",
                message,
                Some(at),
                &names,
            ));
        }
    }

    /// One problem for the markers that are cut off together, not one each,
    /// with what is in the way. `lost`: their names, kinds and places.
    pub fn cut_off(&self, lost: &[(&str, &str, Vec3)], stairs: &[Blocked], out: &mut Vec<Problem>) {
        let mut seen = vec![false; self.g.nodes.len()];
        let mut groups: Vec<(Vec<u32>, Vec<usize>)> = Vec::new();
        for (i, (_, _, at)) in lost.iter().enumerate() {
            // One in the air by a floor the player gets to is on its own.
            let node = self.under(*at).filter(|&n| !self.reached(n));
            let same = node.and_then(|n| groups.iter().position(|(area, _)| area.contains(&n)));
            match (same, node) {
                (Some(k), _) => groups[k].1.push(i),
                (None, Some(n)) => {
                    let area = self.around(n, &mut seen, |n| !self.reached(n));
                    groups.push((area, vec![i]));
                }
                (None, None) => groups.push((Vec::new(), vec![i])),
            }
        }
        for (area, markers) in groups {
            let (name, kind, at) = lost[markers[0]];
            // Where the player gets closest.
            let closest = (0..self.g.nodes.len() as u32)
                .filter(|&n| self.reached(n))
                .min_by(|&a, &b| {
                    let far = |n| ((self.pos(n) - at) * Vec3::new(1.0, 0.5, 1.0)).length();
                    far(a).total_cmp(&far(b))
                });
            let mut s = format!("The player cannot reach {kind} {name}");
            match &markers[1..] {
                [] => {}
                more if more.len() <= 4 => {
                    let more: Vec<String> = more
                        .iter()
                        .map(|&i| format!("{} {}", lost[i].1, lost[i].0))
                        .collect();
                    s += &format!(", nor {}, which are in the same place", more.join(", "));
                }
                more => s += &format!(", nor the {} other markers in the same place", more.len()),
            }
            s += ".";
            if area.is_empty() {
                s += " It is not on a floor the player fits on.";
            }
            if let Some(c) = closest {
                let d = self.pos(c) - at;
                let step = self.level.player.step;
                s += &format!(
                    " The closest the player gets is {:.1} m away",
                    Vec2::new(d.x, d.z).length()
                );
                if -d.y > step {
                    s += &format!(" and {:.1} m lower", -d.y);
                } else if d.y > step {
                    s += &format!(" and {:.1} m higher", d.y);
                }
                s += &format!(", on {}.", self.piece_at(c));
            }
            if let Some(why) = self.why(&area, stairs) {
                s += " ";
                s += &why;
            }
            let names: Vec<&str> = markers.iter().map(|&i| lost[i].0).collect();
            let at = closest.map_or(at, |n| self.pos(n));
            out.push(problem(Severity::Error, "reach", s, Some(at), &names));
        }
    }

    /// What keeps the player out of a place.
    fn why(&self, area: &[u32], stairs: &[Blocked]) -> Option<String> {
        if area.is_empty() {
            return None;
        }
        let p = &self.level.player;
        let inside: std::collections::HashSet<u32> = area.iter().copied().collect();
        // Stairs that would lead there.
        for b in stairs {
            let near = area.iter().any(|&n| {
                let d = self.pos(n) - b.top;
                d.y.abs() <= p.step && Vec2::new(d.x, d.z).length() < 1.5
            });
            if near {
                let name = self.level.pieces[b.piece].name();
                return Some(format!("{name} would lead there, but runs into {}.", b.by));
            }
        }
        // The two places, one on each side, that are the closest.
        let (nx, nz) = (self.f.nx as isize, self.f.nz as isize);
        let mut near = vec![u32::MAX; self.f.nx * self.f.nz];
        let mut queue = VecDeque::new();
        for &n in area {
            let node = &self.g.nodes[n as usize];
            let col = node.iz * self.f.nx + node.ix;
            if near[col] == u32::MAX {
                near[col] = n;
                queue.push_back((col, 0));
            }
        }
        let most = (LOOK_AROUND / self.f.cell) as usize;
        let mut best: Option<(f32, u32, u32)> = None;
        while let Some((col, far)) = queue.pop_front() {
            let b = near[col];
            for &a in self.g.by_col[col].iter().filter(|&&a| self.reached(a)) {
                let d = self.pos(a) - self.pos(b);
                let score = Vec2::new(d.x, d.z).length() + d.y.abs() * 1.5;
                if best.is_none_or(|(s, ..)| score < s) {
                    best = Some((score, a, b));
                }
            }
            if far >= most {
                continue;
            }
            let (ix, iz) = ((col % self.f.nx) as isize, (col / self.f.nx) as isize);
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let (x, z) = (ix + dx, iz + dz);
                if x < 0 || z < 0 || x >= nx || z >= nz {
                    continue;
                }
                let to = (z * nx + x) as usize;
                if near[to] == u32::MAX {
                    near[to] = b;
                    queue.push_back((to, far + 1));
                }
            }
        }
        let Some((_, a, b)) = best else {
            return Some(format!(
                "Nothing the player gets to is within {LOOK_AROUND:.0} m of {}.",
                self.piece_at(area[0])
            ));
        };
        debug_assert!(inside.contains(&b));
        let (pa, pb) = (self.pos(a), self.pos(b));
        let (na, nb) = (self.piece_at(a), self.piece_at(b));
        let flat = Vec2::new(pb.x - pa.x, pb.z - pa.z).length();
        let up = pb.y - pa.y;
        if up.abs() <= p.height
            && let Some(wall) = self.between(pa, pb)
        {
            let mid = (pa + pb) / 2.0;
            return Some(format!(
                "{wall} is in the way between {na} and {nb} at ({:.1}, {:.1}, {:.1}): make an \
                 opening or a way around it.",
                mid.x, mid.y, mid.z
            ));
        }
        if up > p.jump {
            return Some(format!(
                "{nb} is {up:.1} m higher than {na} next to it, and the player jumps {:.2} m: add \
                 stairs, a ramp or a lift.",
                p.jump
            ));
        }
        let most = p.jump_reach(up).unwrap_or(0.0) * 0.92;
        if flat > most {
            let height = if up.abs() > p.step {
                format!(
                    " and {:.1} m {}",
                    up.abs(),
                    if up > 0.0 { "up" } else { "down" }
                )
            } else {
                String::new()
            };
            return Some(format!(
                "From {na} to {nb} it is {flat:.1} m across{height}: the player jumps {most:.1} m \
                 at most there."
            ));
        }
        None
    }

    /// The piece in the way of a body between two places.
    fn between(&self, a: Vec3, b: Vec3) -> Option<&str> {
        let p = &self.level.player;
        let (low, high) = (a.y.max(b.y) + p.step, a.y.max(b.y) + p.height * 0.9);
        let n = (a.distance(b) / 0.1).ceil().max(1.0) as usize;
        let looks: Vec<Vec3> = (0..=n).map(|i| a.lerp(b, i as f32 / n as f32)).collect();
        let hit = self.built.solids.iter().find(|s| {
            let sb = s.shape.bounds();
            s.role.collides()
                && sb.max.y > low
                && sb.min.y < high
                && looks.iter().any(|q| {
                    let cover = s.shape.cover(q.x, q.z, 0.06);
                    cover.is_some_and(|c| c.top > low && c.bottom < high)
                })
        })?;
        Some(self.level.pieces[hit.piece].name())
    }

    /// Long falls on the way to the goal.
    pub fn falls(&self, goal: u32, out: &mut Vec<Problem>) {
        let mut n = goal;
        while let Some((prev, via, _)) = self.from[n as usize] {
            let (a, b) = (self.pos(prev), self.pos(n));
            let far = a.y - b.y;
            if via != Via::Ride && far >= LONG_FALL {
                let (na, nb) = (self.piece_at(prev), self.piece_at(n));
                let (ix, iz) = self.f.index_of(b.x, b.z);
                let near = (1.5 / self.f.cell) as isize;
                let danger = (-near..=near).any(|dz| {
                    (-near..=near).any(|dx| {
                        self.f
                            .burns(ix + dx, iz + dz, b.y - 1.0, self.level.player.height)
                    })
                });
                let danger = if danger {
                    ", right beside a danger"
                } else {
                    ""
                };
                out.push(problem(
                    Severity::Info,
                    "route",
                    format!(
                        "The way to the goal falls {far:.1} m from {na} onto {nb}{danger}. If \
                         players should not have to, give them another way down, or a rail \
                         higher than their jump of {:.2} m to keep them off.",
                        self.level.player.jump
                    ),
                    Some(b),
                    &[na, nb],
                ));
            }
            n = prev;
        }
    }

    /// The rooms the way to `goal` goes through, in order.
    pub fn rooms_to(&self, from: &[Came], goal: u32) -> Vec<String> {
        let rooms: Vec<&Room> = rooms(self.level).collect();
        let mut out: Vec<String> = Vec::new();
        let mut n = goal;
        loop {
            let p = self.pos(n);
            // In a room inside a room, the inner one.
            let here = rooms
                .iter()
                .filter(|r| {
                    (p.x - r.x).abs() <= r.w / 2.0
                        && (p.z - r.z).abs() <= r.d / 2.0
                        && p.y > r.y - 0.5
                        && p.y < r.y + r.h
                })
                .min_by(|a, b| (a.w * a.d * a.h).total_cmp(&(b.w * b.d * b.h)));
            if let Some(r) = here
                && out.last() != Some(&r.name)
            {
                out.push(r.name.clone());
            }
            match from[n as usize] {
                Some((prev, ..)) => n = prev,
                None => break,
            }
        }
        out.reverse();
        out
    }

    /// Another way to `goal` that is not much the same as the fastest, for
    /// levels with more than one.
    pub fn other_way(&self, goal: u32) -> Option<Route> {
        let (start_at, goal_at) = (self.pos(self.start), self.pos(goal));
        let mut on_it = vec![false; self.g.nodes.len()];
        let wide = (1.5 / self.f.cell) as isize;
        let mut n = goal;
        loop {
            let node = &self.g.nodes[n as usize];
            let p = self.pos(n);
            // The two ways may begin and end alike.
            if p.distance(start_at) > 3.0 && p.distance(goal_at) > 3.0 {
                for dz in -wide..=wide {
                    for dx in -wide..=wide {
                        let (x, z) = (node.ix as isize + dx, node.iz as isize + dz);
                        if x < 0 || z < 0 || x >= self.f.nx as isize || z >= self.f.nz as isize {
                            continue;
                        }
                        for &m in &self.g.by_col[z as usize * self.f.nx + x as usize] {
                            if (self.g.nodes[m as usize].y - node.y).abs() < 1.5 {
                                on_it[m as usize] = true;
                            }
                        }
                    }
                }
            }
            match self.from[n as usize] {
                Some((prev, ..)) => n = prev,
                None => break,
            }
        }
        // As if walking there took much longer.
        let (_, from) = super::spread(self.g, Some(self.start), |n| {
            if on_it[n as usize] { 0.5 } else { 0.0 }
        });
        let (mut all, mut same) = (0, 0);
        let mut n = goal;
        while let Some((prev, ..)) = from[n as usize] {
            all += 1;
            same += usize::from(on_it[n as usize]);
            n = prev;
        }
        if all == 0 || same * 3 > all {
            return None;
        }
        let pos = |n: u32| self.pos(n);
        let mut way = super::route(&from, &pos, self.start, goal, &self.level.player);
        way.through = self.rooms_to(&from, goal);
        // The other side of the same room is no other way.
        (way.through != self.rooms_to(self.from, goal)).then_some(way)
    }
}

fn rooms(level: &Level) -> impl Iterator<Item = &Room> {
    level.pieces.iter().filter_map(|p| match p {
        Piece::Room(r) => Some(r),
        _ => None,
    })
}

/// Stairs and ramps without room for the player over them.
pub(super) fn blocked_stairs(level: &Level, built: &Built, out: &mut Vec<Problem>) -> Vec<Blocked> {
    let player = &level.player;
    let mut found = Vec::new();
    for (i, piece) in level.pieces.iter().enumerate() {
        let (b, up, steps) = match piece {
            Piece::Stairs(s) if s.role.standable() => (
                Aabb::footprint(s.x, s.y, s.z, s.w, s.h, s.d),
                s.up,
                s.step_count(),
            ),
            Piece::Ramp(r) if r.role.standable() => {
                (Aabb::footprint(r.x, r.y, r.z, r.w, r.h, r.d), r.up, 0)
            }
            _ => continue,
        };
        let c = b.center();
        // The middle of the low end, and of the high end.
        let (low, high) = match up {
            Dir::North => (c.with_z(b.max.z), c.with_z(b.min.z)),
            Dir::South => (c.with_z(b.min.z), c.with_z(b.max.z)),
            Dir::East => (c.with_x(b.min.x), c.with_x(b.max.x)),
            Dir::West => (c.with_x(b.max.x), c.with_x(b.min.x)),
        };
        let above: Vec<_> = built
            .solids
            .iter()
            .filter(|s| {
                let sb = s.shape.bounds();
                s.piece != i
                    && s.role.collides()
                    && sb.overlaps_xz(&b)
                    && sb.max.y > b.min.y + player.step
                    && sb.min.y < b.max.y + player.height
            })
            .collect();
        let looks = (low.distance(high) / 0.1).ceil().max(1.0) as usize;
        // Where it is first too low, and everything that makes it so.
        let mut first: Option<f32> = None;
        let mut by: Vec<(usize, Part)> = Vec::new();
        let (mut under, mut over) = (f32::INFINITY, f32::NEG_INFINITY);
        for k in 0..looks {
            let t = (k as f32 + 0.5) / looks as f32;
            let rise = match steps {
                0 => t,
                n => ((t * n as f32).floor() + 1.0) / n as f32,
            };
            let feet = b.min.y + (b.max.y - b.min.y) * rise;
            let at = low.lerp(high, t);
            // The back of the body is still under what the middle is past.
            let back = at - (high - low).normalize() * player.radius * 0.9;
            for s in &above {
                if let Some(c) = s.shape.cover(back.x, back.z, 0.02)
                    && c.bottom < feet + player.height * 0.98
                    && c.bottom > feet + player.step
                {
                    first.get_or_insert(k as f32 / looks as f32);
                    if !by.contains(&(s.piece, s.part)) {
                        by.push((s.piece, s.part));
                    }
                    (under, over) = (under.min(c.bottom), over.max(c.top));
                }
                let Some(c) = s.shape.cover(at.x, at.z, 0.02) else {
                    continue;
                };
                // What is not much over the steps is a part of them, or a
                // floor they end at.
                if c.bottom < feet + player.height && c.bottom > feet - 0.01
                    || c.top > feet + player.step && c.bottom < feet
                {
                    first.get_or_insert(k as f32 / looks as f32);
                    if !by.contains(&(s.piece, s.part)) {
                        by.push((s.piece, s.part));
                    }
                    (under, over) = (under.min(c.bottom), over.max(c.top));
                }
            }
        }
        let Some(first) = first else { continue };
        let names: Vec<String> = by
            .iter()
            .map(|(p, part)| {
                let name = level.pieces[*p].name();
                match part {
                    Part::Floor => format!("the floor of {name}"),
                    Part::Ceiling => format!("the ceiling of {name}"),
                    Part::Wall(_) => format!("a wall of {name}"),
                    _ => name.to_string(),
                }
            })
            .collect();
        let what = names.join(" and ");
        let slabs = by
            .iter()
            .all(|(_, part)| matches!(part, Part::Floor | Part::Ceiling));
        let fix = if slabs {
            // With room for the body to come up through it.
            let back = (player.radius + 0.3) / low.distance(high);
            let hole = low.lerp(high, (first - back).max(0.0));
            let hole = Aabb::new(hole.with_y(under - 0.1), high.with_y(over + 0.1));
            let (mut size, mid) = (hole.size(), hole.center());
            if up.along_z() {
                size.x = b.size().x;
            } else {
                size.z = b.size().z;
            }
            let r = |v: f32| (v * 100.0).round() / 100.0;
            format!(
                "Add a cut at x {}, y {}, z {} with w {}, h {}, d {}.",
                r(mid.x),
                r(under - 0.1),
                r(mid.z),
                r(size.x),
                r(size.y),
                r(size.z)
            )
        } else {
            "Move one of them.".into()
        };
        let name = piece.name();
        let mut names = vec![name];
        names.extend(by.iter().map(|(p, _)| level.pieces[*p].name()));
        names.dedup();
        out.push(problem(
            Severity::Warning,
            "stairs",
            format!(
                "{name} runs into {what}: the player needs {:.2} m over every step. {fix}",
                player.height
            ),
            Some(low.lerp(high, first).with_y(under)),
            &names,
        ));
        found.push(Blocked {
            piece: i,
            top: high.with_y(b.max.y),
            by: what,
        });
    }
    found
}

/// Rooms right over each other that do not quite meet.
pub(super) fn storeys(level: &Level, out: &mut Vec<Problem>) {
    let all: Vec<&Room> = rooms(level).collect();
    for low in all.iter().filter(|r| r.walls || r.ceiling) {
        let shared = |up: &Room| {
            let w = (low.x + low.w / 2.0).min(up.x + up.w / 2.0)
                - (low.x - low.w / 2.0).max(up.x - up.w / 2.0);
            let d = (low.z + low.d / 2.0).min(up.z + up.d / 2.0)
                - (low.z - low.d / 2.0).max(up.z - up.d / 2.0);
            w.max(0.0) * d.max(0.0)
        };
        let above = all
            .iter()
            .filter(|up| up.floor && up.y > low.y + 1.5 && shared(up) > low.w * low.d * 0.25)
            .min_by(|a, b| a.y.total_cmp(&b.y));
        let Some(up) = above else { continue };
        let slab = if low.ceiling { SLAB } else { 0.0 };
        // From the top of the low room to the underside of the floor.
        let gap = up.y - SLAB - (low.y + low.h + slab);
        let right = up.y - SLAB - slab - low.y;
        let fits = format!(
            "For the two to meet, give {} h {:.2}.",
            low.name,
            (right * 100.0).round() / 100.0
        );
        let message = if (0.03..1.5).contains(&gap) {
            format!(
                "There is a gap of {gap:.2} m between the top of {} and the floor of {} (floors \
                 and ceilings are {SLAB} m thick). {fits}",
                low.name, up.name
            )
        } else if (-1.5..-SLAB - 0.03).contains(&gap) {
            format!(
                "{} is so high that it sticks {:.2} m up into {}. {fits}",
                low.name,
                -gap - SLAB,
                up.name
            )
        } else {
            continue;
        };
        out.push(problem(
            Severity::Info,
            "storey",
            message,
            Some(Vec3::new(low.x, low.y + low.h, low.z)),
            &[&low.name, &up.name],
        ));
    }
}

/// Rooms that little or no light of lamps or day gets to, in a level with lamps.
pub(super) fn dark_rooms(level: &Level, built: &Built, out: &mut Vec<Problem>) {
    let closed: Vec<&Room> = rooms(level).filter(|r| r.ceiling).collect();
    if closed.is_empty() || !gives_light(level) {
        return;
    }
    let lights = Lights::new(level, built, |_| [1.0; 3]);
    let dark = |p: Vec3| {
        let [r, g, b, sky] = lights.at(p);
        r.max(g).max(b) < 0.06 && sky < 0.05
    };
    for r in closed {
        let looks = (0..9).map(|i| {
            let part = |k: i32| (k - 1) as f32 * 0.35;
            let (x, z) = (r.x + part(i % 3) * r.w, r.z + part(i / 3) * r.d);
            // Over lava or water that fills the bottom, or a crate.
            let tops = built.solids.iter().filter_map(|s| s.shape.top_at(x, z));
            let tops = tops.filter(|y| (r.y..r.y + r.h * 0.7).contains(y));
            let floor = tops.fold(r.y, f32::max);
            Vec3::new(x, floor + 1.2f32.min((r.y + r.h - floor) * 0.5), z)
        });
        // A dark corner is no problem, a room with one lit corner is.
        let n = looks.filter(|p| dark(*p)).count();
        if n >= 6 {
            out.push(problem(
                Severity::Info,
                "light",
                match n {
                    9 => format!(
                        "{} is dark in play mode: no light of a lamp gets there. Add a lamp.",
                        r.name
                    ),
                    _ => format!(
                        "{} is mostly dark in play mode: {n} of 9 places in it get no light. Add \
                         a lamp, or more power.",
                        r.name
                    ),
                },
                Some(Vec3::new(r.x, r.y, r.z)),
                &[&r.name],
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::check::{Report, check};
    use crate::command::{apply_all, parse};
    use crate::level::{Level, Preset};

    /// A hall of 12 by 12 metres with the start in the west and the goal in
    /// the east, and `more`.
    fn hall(more: &str) -> Report {
        let text = format!(
            r#"[{{"op":"add","piece":{{"kind":"room","name":"hall","w":12,"d":12,"h":3.6}}}},
            {{"op":"add","piece":{{"kind":"marker","name":"start","x":-4}}}},
            {{"op":"add","piece":{{"kind":"marker","marker":"goal","name":"end","x":4}}}},
            {more}]"#
        );
        let mut l = Level::new("t", Preset::Fps);
        apply_all(&mut l, &parse(&text).unwrap()).unwrap();
        check(&l)
    }

    fn of<'a>(r: &'a Report, check: &str) -> Vec<&'a str> {
        let all = r.problems.iter().filter(|p| p.check == check);
        all.map(|p| p.message.as_str()).collect()
    }

    #[test]
    fn a_pit_without_a_way_out_is_a_trap_until_stairs_lead_out() {
        let pit = r#"{"op":"add","piece":{"kind":"cut","name":"hole","z":-3.5,"y":-1,"h":2,"w":4,"d":4}},
            {"op":"add","piece":{"kind":"room","name":"pit","z":-3.5,"y":-3,"h":2.8,"w":4,"d":4}}"#;
        let r = hall(pit);
        let traps = of(&r, "trap");
        assert_eq!(traps.len(), 1, "{:?}", r.problems);
        assert!(traps[0].contains("pit at y -3.0") && traps[0].contains("from hall"));
        let out = format!(
            r#"{pit},{{"op":"add","piece":{{"kind":"stairs","name":"out","z":-3.5,"x":-1,"y":-3,"w":1.2,"d":3.4,"h":3,"up":"north","steps":8}}}}"#
        );
        let r = hall(&out);
        assert_eq!(of(&r, "trap"), Vec::<&str>::new(), "{:?}", r.problems);
    }

    #[test]
    fn a_teleporter_into_a_closed_room_or_into_lava_is_reported() {
        let cell = r#"{"op":"add","piece":{"kind":"room","name":"cell","x":30,"w":4,"d":4}},
            {"op":"add","piece":{"kind":"teleporter","name":"tp","z":4,"to_x":30,"to_z":0}}"#;
        let r = hall(cell);
        let traps = of(&r, "trap");
        assert_eq!(traps.len(), 1, "{:?}", r.problems);
        assert!(traps[0].contains("Teleporter tp comes out on cell"));
        let lava = r#"{"op":"add","piece":{"kind":"block","name":"lava","role":"danger","z":4,"w":3,"d":3,"h":0.1}},
            {"op":"add","piece":{"kind":"teleporter","name":"tp","z":-4,"to_x":0,"to_z":4}}"#;
        let r = hall(lava);
        assert!(of(&r, "marker")[0].contains("comes out in lava"), "{r:?}");
        assert_eq!(r.errors(), 1);
    }

    #[test]
    fn stairs_into_a_ceiling_are_named_with_the_cut_that_frees_them() {
        let up = r#"{"op":"set","name":"hall","fields":{"ceiling":true}},
            {"op":"add","piece":{"kind":"room","name":"up","y":4,"w":12,"d":12}},
            {"op":"add","piece":{"kind":"marker","marker":"pickup","name":"gem","x":4,"y":4,"z":4}},
            {"op":"add","piece":{"kind":"marker","marker":"pickup","name":"key","x":4,"y":4,"z":0}},
            {"op":"add","piece":{"kind":"stairs","name":"st","h":4,"d":6}}"#;
        let r = hall(up);
        let lost = of(&r, "reach");
        assert_eq!(lost.len(), 1, "one error for both: {:?}", r.problems);
        assert!(lost[0].contains("gem") && lost[0].contains("pickup key"));
        assert!(
            lost[0].contains("st would lead there, but runs into"),
            "{}",
            lost[0]
        );
        let stairs = of(&r, "stairs");
        assert!(stairs[0].contains("the floor of up"), "{}", stairs[0]);
        // The cut it asks for is the one that is needed.
        let words: Vec<&str> = stairs[0]
            .split("Add a cut at ")
            .nth(1)
            .unwrap()
            .split([' ', ','])
            .filter(|w| !w.is_empty())
            .collect();
        let value = |k: &str| {
            let i = words.iter().position(|w| *w == k).unwrap();
            words[i + 1].trim_end_matches('.').to_string()
        };
        let fields: Vec<String> = ["x", "y", "z", "w", "h", "d"]
            .iter()
            .map(|k| format!("\"{k}\":{}", value(k)))
            .collect();
        let cut = format!(
            r#"{up},{{"op":"add","piece":{{"kind":"cut","name":"c",{}}}}}"#,
            fields.join(",")
        );
        let r = hall(&cut);
        assert_eq!(of(&r, "stairs"), Vec::<&str>::new(), "{:?}", r.problems);
        assert_eq!(r.errors(), 0, "{:?}", r.problems);
    }

    #[test]
    fn what_cuts_a_place_off_is_said_with_numbers() {
        let ledge = |h: f32| {
            hall(&format!(
                r#"{{"op":"add","piece":{{"kind":"block","name":"ledge","role":"floor","z":-4,"w":4,"d":3,"h":{h}}}}},
                {{"op":"add","piece":{{"kind":"marker","marker":"checkpoint","name":"top","z":-4,"y":{h}}}}}"#
            ))
        };
        let r = ledge(2.5);
        let why = of(&r, "reach")[0].to_string();
        assert!(why.contains("ledge is 2.5 m higher than hall"), "{why}");
        assert!(of(&ledge(1.0), "reach").is_empty());
        let r = hall(
            r#"{"op":"add","piece":{"kind":"room","name":"next","x":10,"w":8,"d":12}},
            {"op":"add","piece":{"kind":"marker","marker":"pickup","name":"gem","x":10}}"#,
        );
        let why = of(&r, "reach")[0].to_string();
        assert!(
            why.contains("hall is in the way") || why.contains("next is in the way"),
            "{why}"
        );
    }

    #[test]
    fn storeys_that_do_not_meet_say_the_height_that_fits() {
        let up = |h: f32| {
            hall(&format!(
                r#"{{"op":"set","name":"hall","fields":{{"ceiling":true,"h":{h}}}}},
                {{"op":"add","piece":{{"kind":"room","name":"up","y":6,"w":12,"d":12}}}}"#
            ))
        };
        let r = up(5.0);
        let gap = of(&r, "storey")[0].to_string();
        assert!(gap.contains("0.60 m") && gap.contains("h 5.60"), "{gap}");
        assert!(of(&up(5.6), "storey").is_empty());
        assert!(of(&up(6.4), "storey")[0].contains("sticks 0.60 m up into up"));
    }

    #[test]
    fn a_closed_room_without_a_lamp_is_dark_once_there_are_lamps() {
        let cell = r#"{"op":"add","piece":{"kind":"room","name":"cell","x":20,"w":4,"d":4,"ceiling":true}}"#;
        assert!(of(&hall(cell), "light").is_empty(), "daylight everywhere");
        let lamp = |x: f32| {
            let lamp = format!(r#"{{"op":"add","piece":{{"kind":"lamp","x":{x},"y":2}}}}"#);
            hall(&format!("{cell},{lamp}"))
        };
        assert!(of(&lamp(0.0), "light")[0].contains("cell is dark"));
        assert!(of(&lamp(20.0), "light").is_empty());
    }

    #[test]
    fn enemies_out_of_reach_and_long_falls_are_mentioned() {
        let r = hall(
            r#"{"op":"add","piece":{"kind":"room","name":"cell","x":20,"w":4,"d":4}},
            {"op":"add","piece":{"kind":"marker","marker":"enemy","name":"orc","x":20}},
            {"op":"add","piece":{"kind":"marker","marker":"enemy","name":"rat","z":4}}"#,
        );
        let said = of(&r, "reach");
        assert!(said.len() == 1 && said[0].contains("Enemy orc"), "{said:?}");
        assert_eq!(r.errors(), 0);
        assert_eq!(r.unreached[0].piece, "cell");
        // The start on a tower of 6 metres.
        let r = hall(
            r#"{"op":"add","piece":{"kind":"block","name":"tower","role":"floor","x":-4,"w":3,"d":3,"h":6}},
            {"op":"set","name":"start","fields":{"y":6}}"#,
        );
        let falls = of(&r, "route");
        assert!(falls[0].contains("falls 6.0 m from tower"), "{falls:?}");
    }

    #[test]
    fn a_second_way_through_other_rooms_is_told_too() {
        let r = hall(
            r#"{"op":"delete","names":["hall","end"]},
            {"op":"add","piece":{"kind":"room","name":"west","x":-4,"w":6,"d":6}},
            {"op":"add","piece":{"kind":"room","name":"mid","x":2,"w":6,"d":6}},
            {"op":"add","piece":{"kind":"room","name":"east","x":8,"w":6,"d":6}},
            {"op":"add","piece":{"kind":"room","name":"hallway","x":2,"z":6,"w":18,"d":6}},
            {"op":"add","piece":{"kind":"marker","marker":"goal","name":"end","x":8}},
            {"op":"add","piece":{"kind":"opening","room":"west","side":"east"}},
            {"op":"add","piece":{"kind":"opening","room":"mid","side":"east"}},
            {"op":"add","piece":{"kind":"opening","room":"west","side":"south"}},
            {"op":"add","piece":{"kind":"opening","room":"east","side":"south"}}"#,
        );
        assert_eq!(r.route.unwrap().through, ["west", "mid", "east"]);
        assert_eq!(r.other_route.unwrap().through, ["west", "hallway", "east"]);
    }

    #[test]
    fn a_lit_room_with_deep_lava_is_not_called_dark() {
        let r = hall(
            r#"{"op":"add","piece":{"kind":"room","name":"pit","x":30,"w":8,"d":8,"h":6,"ceiling":true}},
            {"op":"add","piece":{"kind":"lamp","name":"l","x":30,"y":3,"power":25}},
            {"op":"add","piece":{"kind":"block","name":"lava","x":30,"w":7.6,"d":7.6,"h":1.4,"role":"danger"}}"#,
        );
        assert!(
            !of(&r, "light").iter().any(|m| m.contains("pit")),
            "{:?}",
            r.problems
        );
    }
}

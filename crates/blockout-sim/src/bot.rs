//! The headless player: runs a route of points with the real movement, and
//! says where it got stuck, fell or got hurt.

use blockout_core::Level;
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::{MoveInput, Sim, forward_dir};

/// How the headless player runs a route.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BotOptions {
    /// Give up after this long, in seconds.
    pub max_seconds: f32,
    /// Stuck after this long without getting closer to the next point.
    pub stuck_seconds: f32,
    /// Run rather than walk.
    pub run: bool,
    /// The run is done as soon as the feet are in this box (its lowest and
    /// its highest corner), wherever the route goes on to: see
    /// [`blockout_core::check::touch`].
    pub take: Option<[[f32; 3]; 2]>,
}

impl Default for BotOptions {
    fn default() -> Self {
        Self {
            max_seconds: 120.0,
            stuck_seconds: 3.0,
            run: true,
            take: None,
        }
    }
}

/// What happened on the run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BotResult {
    /// Points reached, in order.
    pub reached: usize,
    /// Every point was reached.
    pub complete: bool,
    pub seconds: f32,
    /// The feet, about ten times a second.
    pub trail: Vec<[f32; 3]>,
    /// Where it stopped making progress, if it did.
    pub stuck_at: Option<[f32; 3]>,
    /// Fell out of the level.
    pub fell: bool,
    /// Touched a danger shape.
    pub died: bool,
    /// Where it got nowhere and went back for another try.
    #[serde(default)]
    pub retries: Vec<[f32; 3]>,
    /// The pieces that kept it from moving on, each time with the number of
    /// points the trail had then.
    #[serde(skip)]
    pub blocked: Vec<(usize, usize)>,
    /// What happened, in one sentence.
    pub message: String,
}

/// Points closer than this (on the ground plane) count as reached.
const REACH: f32 = 0.5;
/// ... and within this height.
const REACH_Y: f32 = 1.0;
const FRAME: f32 = 1.0 / 60.0;

fn fmt(v: Vec3) -> String {
    format!("({:.1}, {:.1}, {:.1})", v.x, v.y, v.z)
}

/// What to do about a lift on the way to a point.
#[derive(Debug, Clone, Copy, PartialEq)]
enum LiftStep {
    Wait,
    GoTo(Vec3),
}

fn lift_step(sim: &Sim, wp: Vec3) -> Option<LiftStep> {
    let feet = sim.state().feet;
    let step = sim.level_player().step;
    let top = |l: &crate::Mover, moved: Vec3| {
        let b = l.start;
        Vec3::new(b.center().x, b.max.y, b.center().z) + moved
    };
    // Standing on one: stay while it still goes nearer to the point.
    if let Some(i) = sim.lift_under() {
        let l = &sim.lifts[i];
        let way = l.lift.moved(l.lift.wait + l.lift.seconds);
        let (from, to, now) = (top(l, Vec3::ZERO), top(l, way), top(l, l.moved));
        let end = if to.distance(wp) < from.distance(wp) {
            to
        } else {
            from
        };
        // Off at a floor on the way up or down.
        if (way.with_y(0.0).length() < 0.1) && (end.y - wp.y).abs() > step {
            return (now.y < wp.y - 0.3 || now.y > wp.y + 1.5).then_some(LiftStep::Wait);
        }
        return (now.distance(end) > 0.1).then_some(LiftStep::Wait);
    }
    // The point is on one: get on where the player is.
    for l in &sim.lifts {
        let half = l.start.size() / 2.0;
        let way = l.lift.moved(l.lift.wait + l.lift.seconds);
        let from = top(l, Vec3::ZERO);
        let on = |p: Vec3| {
            (wp.x - p.x).abs() < half.x && (wp.z - p.z).abs() < half.z && (wp.y - p.y).abs() < 0.6
        };
        if !on(from) {
            continue;
        }
        let to = from + way;
        let flat = |a: Vec3| Vec2::new(a.x - feet.x, a.z - feet.z).length();
        // The height decides, then the distance.
        let far = |a: Vec3| (a.y - feet.y).abs() * 4.0 + flat(a);
        let end = if far(to) < far(from) { to } else { from };
        let here = top(l, l.moved).distance(end) < 0.1;
        // Close enough to wait at its edge, but not under it.
        let edge = half.x.max(half.z) + sim.level_player().radius + 0.6;
        // On at a floor on its way: as it comes up from below.
        let (low, high) = (from.y.min(to.y), from.y.max(to.y));
        if way.with_y(0.0).length() < 0.1
            && feet.y > low + step
            && feet.y < high - step
            && flat(from) < edge + 2.0
        {
            let now = top(l, l.moved).y;
            let soon = l.lift.moved(sim.clock + 0.05).y > l.moved.y;
            return Some(if soon && now < feet.y + 0.1 && now > feet.y - 3.5 {
                LiftStep::GoTo(from.with_y(feet.y))
            } else {
                LiftStep::Wait
            });
        }
        if (end.y - feet.y).abs() > step + 0.5 || flat(end) > edge + 2.0 {
            return None;
        }
        return Some(if here {
            LiftStep::GoTo(end)
        } else {
            LiftStep::Wait
        });
    }
    None
}

/// Runs from `start` (feet) through `waypoints` in order.
pub fn play_route(level: &Level, start: Vec3, waypoints: &[Vec3], opts: &BotOptions) -> BotResult {
    let mut sim = Sim::new(level);
    let p = level.player;
    sim.spawn(start);
    let mut t = 0.0f32;
    let mut next = 0usize;
    let mut trail = vec![start.to_array()];
    let mut last_sample = 0.0f32;
    let mut best = f32::INFINITY;
    let mut last_progress = 0.0f32;
    let mut stall = 0.0f32;
    let retries = std::cell::RefCell::new(Vec::new());
    let blocked = std::cell::RefCell::new(Vec::new());
    let result = |reached: usize,
                  t: f32,
                  trail: Vec<[f32; 3]>,
                  stuck_at: Option<Vec3>,
                  fell: bool,
                  died: bool,
                  message: String| BotResult {
        reached,
        complete: reached == waypoints.len() && stuck_at.is_none() && !fell && !died,
        seconds: t,
        trail,
        stuck_at: stuck_at.map(|v| v.to_array()),
        fell,
        died,
        message: match retries.borrow().len() {
            0 => message,
            1 => format!("{message} It got stuck on the way and needed another try."),
            n => format!("{message} It got stuck on the way and needed {n} more tries."),
        },
        retries: retries.borrow().clone(),
        blocked: blocked.take(),
    };
    let total = waypoints.len();
    let mut rides = 0;
    // Rides since the last new point, and times gone back for another try.
    let mut again = 0;
    let mut tries = 0;
    let mut furthest = 0;
    let take = opts
        .take
        .map(|[a, b]| blockout_core::geom::Aabb::new(Vec3::from(a), Vec3::from(b)));
    // For a jump that needs speed: the point it leads to, and a place a few
    // steps back to run up from.
    let mut run_up: Option<(usize, Option<(Vec3, f32)>)> = None;
    // For a point down below an edge: which way over it, since when, and how
    // many ways were tried.
    let mut off_edge: Option<(usize, Vec3, f32, usize)> = None;

    while t < opts.max_seconds {
        let s = *sim.state();
        if let Some((piece, n)) = sim.last_ride
            && n != rides
        {
            // The pad or teleporter took over before its point was reached.
            rides = n;
            again += 1;
            let near = |p: &Vec3| {
                blockout_core::geom::piece_bounds(level, &level.pieces[piece])
                    .is_some_and(|b| p.clamp(b.min, b.max).distance(*p) < 1.5)
            };
            if let Some(k) = waypoints[next..].iter().take(3).position(near) {
                // All the points on it are behind the player now.
                next += k;
                next += waypoints[next..].iter().take_while(|p| near(p)).count();
                best = f32::INFINITY;
                last_progress = t;
            }
        }
        if take.is_some_and(|b| s.feet.clamp(b.min, b.max) == s.feet) {
            trail.push(s.feet.to_array());
            return result(
                total,
                t,
                trail,
                None,
                false,
                false,
                format!("Got it in {t:.1} s."),
            );
        }
        // On a lift, the points on it are reached: the next one is where it
        // goes.
        if let Some(i) = sim.lift_under() {
            let b = sim.lifts[i].start;
            let on = |p: Vec3| {
                p.x > b.min.x
                    && p.x < b.max.x
                    && p.z > b.min.z
                    && p.z < b.max.z
                    && (p.y - b.max.y).abs() < 0.6
            };
            while next + 1 < total && on(waypoints[next]) {
                next += 1;
                best = f32::INFINITY;
                last_progress = t;
            }
        }
        // Points already reached (several can be reached in one frame).
        while next < total {
            let d = waypoints[next] - s.feet;
            let missed = !s.grounded && d.y < -REACH;
            // Before a long straight way, such as a jump past a corner, the
            // point itself has to be reached, or passed.
            let before = if next == 0 {
                start
            } else {
                waypoints[next - 1]
            };
            let passed = d.with_y(0.0).dot((waypoints[next] - before).with_y(0.0)) <= 0.0;
            let long = waypoints
                .get(next + 1)
                .is_some_and(|w| (*w - waypoints[next]).with_y(0.0).length() > 1.5);
            let near = if long && s.grounded && !passed {
                0.25
            } else {
                REACH
            };
            if Vec2::new(d.x, d.z).length() < near && d.y.abs() < REACH_Y && !missed {
                next += 1;
                best = f32::INFINITY;
                last_progress = t;
            } else {
                break;
            }
        }
        if next == total {
            trail.push(s.feet.to_array());
            return result(
                total,
                t,
                trail,
                None,
                false,
                false,
                format!("Reached all {total} points in {t:.1} s."),
            );
        }
        if next > furthest {
            furthest = next;
            again = 0;
        }
        let wp = waypoints[next];
        let d = wp - s.feet;
        let flat = Vec2::new(d.x, d.z);
        let dist = flat.length();
        if dist + d.y.abs() * 0.5 < best - 0.05 {
            best = dist + d.y.abs() * 0.5;
            last_progress = t;
        }
        // Missed a jump or a landing: back to the last point the player can
        // walk to, for another try.
        if t - last_progress > opts.stuck_seconds && tries < 3 && s.grounded && again < 8 {
            let body = Vec3::Y * p.height * 0.6;
            let back = (0..=next).rev().skip(1).take(12).find(|&k| {
                let way = waypoints[k] - s.feet;
                way.y.abs() < p.step + 0.1
                    && way.length() > REACH
                    && sim
                        .raycast(s.feet + body, way.normalize(), way.length())
                        .is_none()
            });
            if let Some(k) = back {
                tries += 1;
                retries.borrow_mut().push(s.feet.to_array());
                next = k;
                best = f32::INFINITY;
                last_progress = t;
                run_up = None;
                off_edge = None;
                continue;
            }
        }
        if t - last_progress > opts.stuck_seconds || again >= 8 {
            trail.push(s.feet.to_array());
            return result(
                next,
                t,
                trail,
                Some(s.feet),
                false,
                false,
                format!(
                    "Stuck at {} after reaching {next} of {total} points; the next is {:.1} m away.",
                    fmt(s.feet),
                    d.length()
                ),
            );
        }

        // Lifts: wait for one, get on, and stand still while it moves.
        let lift = lift_step(&sim, wp);
        if lift.is_some() {
            last_progress = t;
        }
        let (d, dist) = match lift {
            Some(LiftStep::GoTo(to)) => {
                let d = to - s.feet;
                (d, Vec2::new(d.x, d.z).length())
            }
            _ => (d, dist),
        };
        // The point is the way out of a teleporter: into that.
        let gate = sim.teleporters.iter().find(|(_, b, g)| {
            let out = Vec3::new(g.to_x, g.to_y, g.to_z);
            out.distance(wp) < 1.5 && b.center().distance(s.feet) < wp.distance(s.feet)
        });
        let (d, dist) = match gate {
            Some((_, b, _)) => {
                let d = (b.center() - s.feet).with_y(0.0);
                (d, d.length().max(1.5))
            }
            None => (d, dist),
        };
        // The point is down below the edge the player stands on: over it,
        // the way the route goes.
        let over = lift.is_none() && s.grounded && d.y < -REACH_Y && dist < p.radius + 0.6;
        let drop = if over && off_edge.is_none_or(|e| e.0 != next || e.3 < 1) {
            sim.drop_spot(wp)
        } else {
            None
        };
        let (d, dist) = if let Some(to) = drop {
            // A look at the time, so that this does not go on for ever.
            let since = off_edge.filter(|e| e.0 == next).map_or(t, |e| e.2);
            off_edge = Some((next, Vec3::ZERO, since, usize::from(t - since > 1.5)));
            last_progress = t;
            let d = (to - s.feet).with_y(0.0);
            (d, d.length())
        } else if over {
            // Keeps to one way for a while, then tries another.
            let (way, since, tries) = match off_edge {
                Some((n, way, since, tries))
                    if n == next && t - since < 0.7 && way != Vec3::ZERO =>
                {
                    (way, since, tries)
                }
                last => {
                    let tries = last.filter(|l| l.0 == next).map_or(0, |l| l.3 + 1);
                    let before = if next == 0 {
                        start
                    } else {
                        waypoints[next - 1]
                    };
                    let flat = d.with_y(0.0).normalize_or_zero();
                    let along = (wp - before).with_y(0.0).normalize_or_zero();
                    let first = if dist > 0.28 || along == Vec3::ZERO {
                        flat
                    } else {
                        along
                    };
                    let turn = [0.0, 1.0, 3.0, 2.0][tries % 4] * std::f32::consts::FRAC_PI_2;
                    (glam::Quat::from_rotation_y(turn) * first, t, tries)
                }
            };
            off_edge = Some((next, way, since, tries));
            if tries < 8 {
                last_progress = t;
            }
            let d = d + way * (p.radius + 0.8);
            (d, Vec2::new(d.x, d.z).length())
        } else {
            (d, dist)
        };
        // A few steps back first.
        let back = match run_up {
            Some((n, Some((to, until)))) if n == next && s.grounded => {
                let b = to - s.feet;
                if t > until || Vec2::new(b.x, b.z).length() < 0.25 {
                    run_up = Some((n, None));
                    None
                } else {
                    Some(b)
                }
            }
            _ => None,
        };
        if back.is_some() {
            last_progress = t;
        }
        let d = back.unwrap_or(d);

        let yaw = d.x.atan2(-d.z);
        let speed = if opts.run { p.run } else { p.walk };
        let horiz = Vec2::new(s.velocity.x, s.velocity.z).length();
        if s.grounded && dist > 0.25 && horiz < speed * 0.2 {
            stall += FRAME;
        } else {
            stall = 0.0;
        }
        let mut jump = false;
        if s.grounded && lift.is_none() && back.is_none() && !over {
            // (a) Walking is not getting anywhere.
            if stall > 0.25 {
                jump = true;
            }
            // (b) The floor ends just ahead and the point is farther on.
            if dist > 1.0 {
                let ahead = s.feet + forward_dir(yaw) * (p.radius + 0.15) + Vec3::Y * 0.5;
                // Danger is no ground, however little lower it is.
                let ground = sim.safe_ground(ahead, 0.5 + p.step + 0.3);
                // Farther than walking off the edge gets.
                let falls = (2.0 * -d.y.min(0.0) / p.gravity).sqrt();
                if !ground && (d.y > -p.step * 2.0 || dist > horiz * falls + p.radius) {
                    jump = true;
                    // Too slow for how far it is: run up.
                    let up = p.jump_speed();
                    let air = (up + (up * up - 2.0 * p.gravity * d.y).max(0.0).sqrt()) / p.gravity;
                    // Straight back, or to a side where that is no floor.
                    let behind = [1.2, 0.8, 0.5]
                        .into_iter()
                        .flat_map(|far| [0.0, 0.6, -0.6, 1.2, -1.2].map(|turn| (far, turn)))
                        .map(|(far, turn)| s.feet - forward_dir(yaw + turn) * far)
                        .find(|b| sim.safe_ground(*b + Vec3::Y * 0.5, 0.5 + p.step));
                    // Speed from the way here does not help around a corner.
                    let along = s.velocity.dot(forward_dir(yaw));
                    // Where it comes down, gaining speed in the air.
                    let gain = (speed - along).powi(2) / (2.0 * sim.air_accel());
                    let far = speed * air - gain;
                    let down = s.feet + forward_dir(yaw) * far + Vec3::Y * (d.y + 0.5);
                    let short = far < dist && !sim.safe_ground(down, 0.5 + p.step);
                    if short
                        && run_up.is_none_or(|(n, _)| n != next)
                        && let Some(behind) = behind
                    {
                        run_up = Some((next, Some((behind, t + 1.0))));
                        jump = false;
                    }
                }
            }
            // (c) Danger just ahead: over it.
            if horiz > 0.5 {
                let v = Vec3::new(s.velocity.x, 0.0, s.velocity.z);
                if sim.danger_at(s.feet + v * (FRAME * 3.0) + v / horiz * 0.1) {
                    jump = true;
                }
            }
            // (d) The point is up on a ledge just ahead.
            if d.y > p.step + 0.05 && dist < 1.5 {
                jump = true;
            }
        }
        // Slow down close to a point so the turn to the next one is tight:
        // sooner the faster the player is.
        let brake = (speed * 0.15).max(1.0);
        // Not when the way goes straight on.
        let straight = waypoints.get(next + 1).is_some_and(|w| {
            let on = (*w - wp).with_y(0.0).normalize_or_zero();
            on.dot(d.with_y(0.0).normalize_or_zero()) > 0.9
        });
        let aimed = !over || drop.is_some();
        let mut forward = if dist < brake && s.grounded && !(straight && !over) && aimed {
            (dist / brake).max(0.3)
        } else {
            1.0
        };
        let mut yaw = yaw;
        if lift == Some(LiftStep::Wait) {
            forward = 0.0;
        } else if !s.grounded && !s.thrown && !s.in_water {
            // In a jump or a fall: only as fast as it takes to come down on
            // the point.
            let up = s.velocity.y;
            let left = (up + (up * up - 2.0 * p.gravity * d.y).max(0.0).sqrt()) / p.gravity;
            if left > 0.05 {
                forward = ((dist + 0.15) / left / speed).clamp(0.0, 1.0);
            }
        } else if s.thrown {
            // In a throw: steer so as to be over the point when coming down
            // to its height.
            let v = Vec2::new(s.velocity.x, s.velocity.z);
            let disc = s.velocity.y.powi(2) - 2.0 * p.gravity * d.y;
            let left = (s.velocity.y + disc.max(0.0).sqrt()) / p.gravity;
            let off = Vec2::new(d.x, d.z) / left.max(0.05) - v;
            forward = if off.length() > 0.3 { 1.0 } else { 0.0 };
            yaw = off.x.atan2(-off.y);
            // Not into a wall on the way up: the throw leads past it.
            let body = s.feet + Vec3::Y * p.height * 0.5;
            let wall = sim.raycast(body, forward_dir(yaw), p.radius + 0.2);
            // ... nor under the edge of a floor to land on.
            let sight = wp + Vec3::Y * p.height - body;
            // When that did not work, straight at it.
            let under =
                d.y > 0.0 && again % 2 == 1 && sim.raycast(body, sight, sight.length()).is_some();
            if (s.velocity.y > 0.0 && wall.is_some()) || under || sim.flies_into(take) {
                forward = 0.0;
            }
            // Long ways through the air are fine.
            last_progress = t;
        }
        let input = MoveInput {
            forward,
            run: opts.run,
            jump,
            yaw,
            ..MoveInput::default()
        };
        let s = *sim.step(FRAME, &input);
        t += FRAME;
        if let Some(piece) = sim.blocked_by {
            blocked.borrow_mut().push((trail.len(), piece));
        }
        if t - last_sample >= 0.1 {
            trail.push(s.feet.to_array());
            last_sample = t;
        }
        if s.fell {
            return result(
                next,
                t,
                trail,
                None,
                true,
                false,
                format!(
                    "Fell out of the level after reaching {next} of {total} points, heading for {}.",
                    fmt(wp)
                ),
            );
        }
        if s.in_danger {
            return result(
                next,
                t,
                trail,
                None,
                false,
                true,
                format!(
                    "Touched danger at {} after reaching {next} of {total} points.",
                    fmt(s.feet)
                ),
            );
        }
    }
    let feet = sim.state().feet;
    trail.push(feet.to_array());
    result(
        next,
        t,
        trail,
        None,
        false,
        false,
        format!(
            "Ran out of time ({:.0} s) after reaching {next} of {total} points.",
            opts.max_seconds
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockout_core::level::{
        Block, Dir, Marker, MarkerType, Opening, Piece, Player, Preset, Role, Room, Stairs,
    };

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

    /// Runs the route the reach check finds from the start to the goal.
    fn run_route(level: &Level) -> BotResult {
        let report = blockout_core::check(level);
        let route = report.route.expect("the check finds a route");
        let points: Vec<Vec3> = route.points.iter().map(|p| Vec3::from(*p)).collect();
        play_route(level, start_of(level), &points, &BotOptions::default())
    }

    fn start_of(level: &Level) -> Vec3 {
        let m = level.start().unwrap();
        Vec3::new(m.x, m.y, m.z)
    }

    #[test]
    fn the_headless_player_goes_through_a_door_into_the_next_room() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(Piece::Room(Room {
            name: "a".into(),
            ..Room::default()
        }));
        l.pieces.push(Piece::Room(Room {
            name: "b".into(),
            x: 8.0,
            ..Room::default()
        }));
        l.pieces.push(Piece::Opening(Opening {
            name: "door".into(),
            room: "b".into(),
            side: Dir::West,
            offset: 2.0,
            ..Opening::default()
        }));
        l.pieces
            .push(marker("start", MarkerType::Start, -2.0, 0.0, -2.0));
        l.pieces
            .push(marker("goal", MarkerType::Goal, 10.0, 0.0, -2.0));
        let r = run_route(&l);
        assert!(r.complete, "{}", r.message);
    }

    #[test]
    fn the_headless_player_climbs_stairs_onto_a_platform() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(Piece::Room(Room {
            name: "a".into(),
            ..Room::default()
        }));
        l.pieces.push(Piece::Block(Block {
            name: "platform".into(),
            x: 2.0,
            z: -2.0,
            w: 3.0,
            d: 3.0,
            h: 2.5,
            ..Block::default()
        }));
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
        l.pieces
            .push(marker("start", MarkerType::Start, -2.0, 0.0, 2.0));
        l.pieces
            .push(marker("goal", MarkerType::Goal, 2.0, 2.5, -2.0));
        let r = run_route(&l);
        assert!(r.complete, "{}", r.message);
    }

    fn gap_level(gap: f32) -> Level {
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
            .push(marker("start", MarkerType::Start, -2.0, 0.0, 0.0));
        l.pieces
            .push(marker("goal", MarkerType::Goal, 6.0 + gap, 0.0, 0.0));
        l
    }

    #[test]
    fn the_headless_player_jumps_a_two_metre_gap() {
        let r = run_route(&gap_level(2.0));
        assert!(r.complete, "{}", r.message);
    }

    #[test]
    fn the_player_cannot_jump_a_gap_wider_than_its_jump() {
        let gap = Player::preset(Preset::Fps).jump_distance() + 1.5;
        let l = gap_level(gap);
        // No route exists, so aim straight at the goal.
        let r = play_route(
            &l,
            Vec3::new(-2.0, 0.0, 0.0),
            &[Vec3::new(6.0 + gap, 0.0, 0.0)],
            &BotOptions::default(),
        );
        assert!(!r.complete, "{}", r.message);
        assert!(r.fell, "{}", r.message);
    }

    #[test]
    fn a_wall_in_the_way_leaves_the_headless_player_stuck() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(Piece::Room(Room {
            name: "a".into(),
            ..Room::default()
        }));
        l.pieces.push(Piece::Block(Block {
            name: "wall".into(),
            z: -1.0,
            w: 8.0,
            d: 0.5,
            h: 3.0,
            ..Block::default()
        }));
        let r = play_route(
            &l,
            Vec3::new(0.0, 0.0, 2.0),
            &[Vec3::new(0.0, 0.0, -3.0)],
            &BotOptions::default(),
        );
        assert!(!r.complete);
        assert!(r.stuck_at.is_some(), "{}", r.message);
        assert!(r.seconds < 10.0);
    }

    #[test]
    fn the_headless_player_takes_a_pickup_in_the_air() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(Piece::Room(Room {
            name: "a".into(),
            ..Room::default()
        }));
        l.pieces
            .push(marker("start", MarkerType::Start, -2.0, 0.0, 0.0));
        let high = l.player.jump + 0.6;
        let gem = Marker {
            name: "gem".into(),
            marker: MarkerType::Pickup,
            x: 1.0,
            y: high,
            ..Marker::default()
        };
        l.pieces.push(Piece::Marker(gem.clone()));
        let route = blockout_core::check::routes_to(&l, start_of(&l), &["gem"])
            .unwrap()
            .remove(0);
        let points: Vec<Vec3> = route.unwrap().points.into_iter().map(Vec3::from).collect();
        let b = blockout_core::check::touch(&l.player, &gem);
        let opts = BotOptions {
            take: Some([b.min.to_array(), b.max.to_array()]),
            ..BotOptions::default()
        };
        let r = play_route(&l, Vec3::new(-2.0, 0.0, 0.0), &points, &opts);
        assert!(r.complete, "{}", r.message);
        assert!(r.message.starts_with("Got it"), "{}", r.message);
    }

    #[test]
    fn the_headless_player_steps_off_an_edge_to_a_point_right_below() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(Piece::Room(Room {
            name: "a".into(),
            ..Room::default()
        }));
        l.pieces.push(Piece::Block(Block {
            name: "ledge".into(),
            x: -1.0,
            w: 2.0,
            d: 2.0,
            h: 2.5,
            ..Block::default()
        }));
        let start = Vec3::new(-1.5, 2.5, 0.0);
        let below = [
            Vec3::new(-0.1, 2.5, 0.0),
            Vec3::new(0.4, 0.0, 0.0),
            Vec3::new(-0.2, 0.0, 2.0),
        ];
        let r = play_route(&l, start, &below, &BotOptions::default());
        assert!(r.complete, "{}", r.message);
    }

    /// Lava with a ledge on both sides, `h` high.
    fn lava_level(h: f32) -> Level {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(Piece::Room(Room {
            name: "a".into(),
            w: 8.0,
            d: 16.0,
            ..Room::default()
        }));
        for (name, z, d, h, role) in [
            ("ledge", 3.5, 5.0, h, Role::Floor),
            ("stone", -3.3, 5.0, h, Role::Floor),
            ("lava", 0.0, 15.6, 0.1, Role::Danger),
        ] {
            l.pieces.push(Piece::Block(Block {
                name: name.into(),
                z,
                w: if role == Role::Danger { 7.6 } else { 4.0 },
                h,
                d,
                role,
                ..Block::default()
            }));
        }
        l.pieces
            .push(marker("start", MarkerType::Start, 0.0, h, 5.0));
        l.pieces
            .push(marker("goal", MarkerType::Goal, 0.0, h, -5.0));
        l
    }

    #[test]
    fn the_headless_player_jumps_over_danger_from_a_low_ledge_too() {
        for h in [0.2, 0.4, 1.0] {
            let r = run_route(&lava_level(h));
            assert!(r.complete, "ledge {h}: {}", r.message);
        }
    }

    #[test]
    fn a_run_that_needed_another_try_says_so() {
        let mut l = Level::new("t", Preset::Fps);
        l.pieces.push(Piece::Room(Room {
            name: "a".into(),
            ..Room::default()
        }));
        l.pieces.push(Piece::Block(Block {
            name: "wall".into(),
            z: -1.0,
            w: 8.0,
            d: 0.5,
            h: 3.0,
            ..Block::default()
        }));
        let r = play_route(
            &l,
            Vec3::new(0.0, 0.0, 3.0),
            &[Vec3::new(0.0, 0.0, 2.0), Vec3::new(0.0, 0.0, -3.0)],
            &BotOptions::default(),
        );
        assert!(!r.complete && !r.retries.is_empty(), "{}", r.message);
        assert!(r.message.contains("tr"), "{}", r.message);
    }
}

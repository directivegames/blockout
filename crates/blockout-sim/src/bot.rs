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
}

impl Default for BotOptions {
    fn default() -> Self {
        Self {
            max_seconds: 120.0,
            stuck_seconds: 3.0,
            run: true,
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
        message,
    };
    let total = waypoints.len();

    while t < opts.max_seconds {
        let s = *sim.state();
        // Points already reached (several can be reached in one frame).
        while next < total {
            let d = waypoints[next] - s.feet;
            if Vec2::new(d.x, d.z).length() < REACH && d.y.abs() < REACH_Y {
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
        let wp = waypoints[next];
        let d = wp - s.feet;
        let flat = Vec2::new(d.x, d.z);
        let dist = flat.length();
        if dist + d.y.abs() * 0.5 < best - 0.05 {
            best = dist + d.y.abs() * 0.5;
            last_progress = t;
        }
        if t - last_progress > opts.stuck_seconds {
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
                    dist
                ),
            );
        }

        let yaw = d.x.atan2(-d.z);
        let speed = if opts.run { p.run } else { p.walk };
        let horiz = Vec2::new(s.velocity.x, s.velocity.z).length();
        if s.grounded && dist > 0.6 && horiz < speed * 0.2 {
            stall += FRAME;
        } else {
            stall = 0.0;
        }
        let mut jump = false;
        if s.grounded {
            // (a) Walking is not getting anywhere.
            if stall > 0.25 {
                jump = true;
            }
            // (b) The floor ends just ahead and the point is farther on.
            if dist > 1.0 {
                let ahead = s.feet + forward_dir(yaw) * (p.radius + 0.15) + Vec3::Y * 0.5;
                let ground = sim.raycast(ahead, Vec3::NEG_Y, 0.5 + p.step + 0.3);
                if ground.is_none() && d.y > -p.step * 2.0 {
                    jump = true;
                }
            }
            // (c) The point is up on a ledge just ahead.
            if d.y > p.step + 0.05 && dist < 1.5 {
                jump = true;
            }
        }
        // Slow down close to a point so the turn to the next one is tight.
        let forward = if dist < 1.0 && s.grounded {
            (dist / 1.0).max(0.3)
        } else {
            1.0
        };
        let input = MoveInput {
            forward,
            run: opts.run,
            jump,
            yaw,
            ..MoveInput::default()
        };
        let s = *sim.step(FRAME, &input);
        t += FRAME;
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
        Block, Dir, Marker, MarkerType, Opening, Piece, Player, Preset, Room, Stairs,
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
        let start = level.start().unwrap();
        play_route(
            level,
            Vec3::new(start.x, start.y, start.z),
            &points,
            &BotOptions::default(),
        )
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
}

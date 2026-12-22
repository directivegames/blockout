//! The open level and everything done to it: edits with undo, selection,
//! the tool in hand, the views' cameras, saving and reloading. No window
//! code: the UI calls these methods.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant, SystemTime};

use blockout_core::command::{Command, History};
use blockout_core::geom::{Aabb, Built, build, piece_bounds};
use blockout_core::hull::Hull;
use blockout_core::level::{Level, MarkerType, Piece, Preset, Role};
use blockout_core::shape;
use blockout_core::{Floor, Floors, Pictures, Report, check};
use glam::{Vec2, Vec3};

/// What a click or drag in a view does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// Only selects.
    Select,
    Move,
    Rotate,
    Scale,
    Room,
    /// Works on the corners and sides of one piece.
    Corners,
    Block,
    Ramp,
    Stairs,
    Pillar,
    Opening,
    Cut,
    Brush,
    Curve,
    Lift,
    JumpPad,
    Teleporter,
    Marker(MarkerType),
    Lamp,
    Note,
}

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::Move => "Move",
            Tool::Rotate => "Rotate",
            Tool::Scale => "Scale",
            Tool::Corners => "Corners",
            Tool::Room => "Room",
            Tool::Block => "Block",
            Tool::Ramp => "Ramp",
            Tool::Stairs => "Stairs",
            Tool::Pillar => "Pillar",
            Tool::Opening => "Door",
            Tool::Cut => "Hole",
            Tool::Brush => "Brush",
            Tool::Curve => "Arch",
            Tool::Lift => "Lift",
            Tool::JumpPad => "Jump pad",
            Tool::Teleporter => "Teleporter",
            Tool::Marker(MarkerType::Spawn) => "Spawn",
            Tool::Marker(MarkerType::Start) => "Start",
            Tool::Marker(MarkerType::Goal) => "Goal",
            Tool::Marker(MarkerType::Checkpoint) => "Checkpoint",
            Tool::Marker(MarkerType::Enemy) => "Enemy",
            Tool::Marker(MarkerType::Pickup) => "Pickup",
            Tool::Marker(MarkerType::Camera) => "Camera",
            Tool::Lamp => "Lamp",
            Tool::Note => "Note",
        }
    }

    /// The tool works on the pieces there are; the others make new ones.
    pub fn is_hand(self) -> bool {
        matches!(
            self,
            Tool::Select | Tool::Move | Tool::Rotate | Tool::Scale | Tool::Corners
        )
    }

    /// The key that picks it, as shown.
    pub fn key(self) -> Option<&'static str> {
        Some(match self {
            Tool::Select => "Q",
            Tool::Move => "W",
            Tool::Rotate => "E",
            Tool::Scale => "R",
            Tool::Corners => "Tab",
            Tool::Room => "Shift+R",
            Tool::Block => "B",
            Tool::Stairs => "T",
            Tool::Ramp => "G",
            Tool::Opening => "O",
            _ => return None,
        })
    }

    /// The tool is used by dragging out a rectangle (else by clicking).
    pub fn drags_area(self) -> bool {
        matches!(
            self,
            Tool::Room
                | Tool::Block
                | Tool::Ramp
                | Tool::Stairs
                | Tool::Cut
                | Tool::Brush
                | Tool::Curve
                | Tool::Lift
                | Tool::JumpPad
                | Tool::Teleporter
        )
    }

    pub fn hint(self) -> &'static str {
        match self {
            Tool::Select => "Click a piece, or drag a box around several. Shift adds.",
            Tool::Move => {
                "Drag an arrow, or the piece itself. Shift+drag copies. Hold V for corners, X for no grid."
            }
            Tool::Rotate => "Drag the ring. Boxes and rooms turn by 90°, the rest by any angle.",
            Tool::Scale => "Drag a bar for one side, or the middle for all of them.",
            Tool::Corners => {
                "Drag a corner, or the round dot of a side. Click or draw a box to choose several. Tab when done."
            }
            Tool::Room => "A floor and four walls. Drag out its footprint in the plan view.",
            Tool::Block => {
                "A box: a crate, a table, cover, a platform. Drag out its footprint in the plan view."
            }
            Tool::Ramp => "A slope to walk up. Drag out its footprint in the plan view.",
            Tool::Stairs => {
                "Steps, up to the next floor if there is one. Drag out the footprint in the plan view."
            }
            Tool::Cut => {
                "Cuts through a floor or a wall, as for stairs. Drag out its footprint in the plan view."
            }
            Tool::Brush => "A solid of any shape. Drag out the footprint, then drag its corners.",
            Tool::Curve => "Drag out the footprint of an arch.",
            Tool::Lift => {
                "A platform that goes to and fro. Drag out the footprint, then drag the round handle to where it goes."
            }
            Tool::JumpPad => {
                "Throws the player. Drag out the footprint, then drag the round handle to the top of the throw."
            }
            Tool::Teleporter => {
                "Drag out the footprint, then drag the round handle to where the player comes out."
            }
            Tool::Marker(MarkerType::Start) => "Where the player starts. Click where it goes.",
            Tool::Marker(MarkerType::Goal) => "Where the level ends. Click where it goes.",
            Tool::Marker(MarkerType::Checkpoint) => {
                "A place to go on from after dying. Click where it goes."
            }
            Tool::Marker(MarkerType::Enemy) => "Where an enemy stands. Click where it goes.",
            Tool::Marker(MarkerType::Pickup) => "Something to pick up. Click where it goes.",
            Tool::Marker(MarkerType::Camera) => {
                "A spot to take pictures of the level from. Click where it goes."
            }
            Tool::Marker(MarkerType::Spawn) => {
                "Another place a player can appear. Click where it goes."
            }
            Tool::Opening => "Click on a room's wall in the plan view to cut a door.",
            Tool::Lamp => "Click where it hangs. Play mode shows its light.",
            Tool::Pillar => "A round column. Click where it goes.",
            Tool::Note => "A remark for whoever looks at the level next. Click where it goes.",
        }
    }
}

/// Which views the middle of the window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Split,
    ThreeD,
    Plan,
}

/// The 3D view's camera: it orbits a point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Orbit {
    pub target: Vec3,
    pub distance: f32,
    /// Radians clockwise from north (seen from above).
    pub yaw: f32,
    /// Radians; negative looks down.
    pub pitch: f32,
}

impl Orbit {
    /// The direction the camera looks.
    pub fn forward(&self) -> Vec3 {
        Vec3::new(
            self.yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            -self.yaw.cos() * self.pitch.cos(),
        )
    }

    pub fn eye(&self) -> Vec3 {
        self.target - self.forward() * self.distance
    }

    /// Looks at `b` from the south-west, above.
    pub fn frame(b: &Aabb) -> Self {
        let size = b.size().length().max(4.0);
        Self {
            target: b.center(),
            distance: size * 1.1,
            yaw: 35f32.to_radians(),
            pitch: -38f32.to_radians(),
        }
    }
}

/// The plan view's camera: centre and zoom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanCam {
    /// World (x, z) at the middle of the view.
    pub center: Vec2,
    /// Pixels per metre.
    pub scale: f32,
}

/// A drag in progress, with the level as it was when it began.
#[derive(Debug, Clone)]
pub struct Drag {
    pub before: Level,
    pub label: String,
    /// What the drag's commands are done to: the level before, with the
    /// copies if it drags copies.
    base: Level,
    /// What was selected before.
    selection: Vec<String>,
    /// What it has done so far, in words, for beside the mouse.
    pub says: String,
    /// How far it has moved copies.
    copied: Option<[f32; 3]>,
}

/// The checks running on a level, off the window's thread.
struct Checking {
    report: Receiver<Report>,
    /// What they run on.
    level: Level,
    since: Instant,
    /// Asked for again after a change, so they must run once more.
    again: bool,
}

pub struct Editor {
    pub level: Level,
    pub history: History,
    pub path: Option<PathBuf>,
    /// The level as last saved or loaded, to tell unsaved changes.
    saved: Level,
    pub built: Built,
    /// What the checks found when they last ran: when the level was opened,
    /// or at the last [`Editor::build_checks`].
    pub report: Report,
    /// The level that `report` is about.
    checked: Level,
    /// The level has changed since, so `report` may be wrong.
    pub checks_old: bool,
    checking: Option<Checking>,
    /// Names of the selected pieces.
    pub selection: Vec<String>,
    pub tool: Tool,
    /// The tool to go back to once a new piece is made.
    pub hand: Tool,
    /// The tool to go back to from [`Tool::Corners`].
    before_corners: Tool,
    /// The chosen corners of the selected piece, by their place in
    /// [`blockout_core::shape::points`].
    pub corners: Vec<usize>,
    /// Drags go by steps of the grid.
    pub snap: bool,
    /// The same, or the opposite while X is held. Set for every frame.
    pub snapping: bool,
    /// The corner that a drag has snapped to.
    pub snapped_to: Option<Vec3>,
    /// How far the last copy went, to go on in a row.
    last_copy: Option<[f32; 3]>,
    pub layout: Layout,
    pub orbit: Orbit,
    pub plan: PlanCam,
    /// Plan view: draw only shapes below this height.
    pub cut: Option<f32>,
    pub floors: Floors,
    /// The floor being worked on: the plan view and the piece list show only
    /// this one. `None` is all floors.
    floor: Option<Floor>,
    /// Plan view: outline the floor below.
    pub show_below: bool,
    pub hide_ceilings: bool,
    /// Leave out the walls players do not see.
    pub hide_blockers: bool,
    /// Where the pictures of the materials are.
    pub pictures: Pictures,
    pub show_reach: bool,
    pub drag: Option<Drag>,
    pub plan_drag: Option<crate::plan_view::PlanDrag>,
    /// What the plan view drew last.
    pub plan_layer: Option<crate::plan_view::Layer>,
    pub drag3: Option<crate::view3d::Drag3>,
    /// A short message for the status bar, and when it was set.
    pub notice: Option<(String, Instant)>,
    /// Bumped whenever what the 3D view draws changes.
    pub scene_version: u64,
    /// The last change, to merge a run of small changes (dragging a number)
    /// into one undo step.
    last_change: Option<(String, Instant)>,
    /// The file's time when last read or written, to notice outside edits.
    file_time: Option<SystemTime>,
    last_poll: Instant,
    /// Paths of recent play runs, drawn as trails.
    pub trails: Vec<Vec<Vec3>>,
    /// Asked to frame the level in both views on the next frame.
    pub frame_pending: bool,
    /// Where the plan view was drawn last, in points.
    pub plan_rect: Option<egui::Rect>,
}

impl Editor {
    pub fn new(level: Level, path: Option<PathBuf>) -> Self {
        let built = build(&level);
        let report = check(&level);
        let orbit = built
            .bounds
            .map(|b| Orbit::frame(&b))
            .unwrap_or(Orbit::frame(&Aabb::new(
                Vec3::splat(-8.0),
                Vec3::splat(8.0),
            )));
        let file_time = path.as_deref().and_then(modified);
        let floors = Floors::of(&level);
        let first = floors.at(level.start().map_or(0.0, |m| m.y));
        // A level with this many has them all over its walls, and they would
        // cover what the player sees.
        let blockers = level
            .pieces
            .iter()
            .filter(|p| p.role() == Some(Role::Blocker));
        let hide_blockers = blockers.count() > 20;
        let pictures = path.as_deref().map(Pictures::beside);
        Self {
            saved: level.clone(),
            checked: level.clone(),
            checks_old: false,
            floor: Some(floors.list()[first].clone()),
            floors,
            show_below: true,
            level,
            history: History::default(),
            path,
            built,
            report,
            checking: None,
            selection: Vec::new(),
            tool: Tool::Move,
            hand: Tool::Move,
            before_corners: Tool::Move,
            corners: Vec::new(),
            snap: true,
            snapping: true,
            snapped_to: None,
            last_copy: None,
            layout: Layout::Split,
            orbit,
            plan: PlanCam {
                center: Vec2::ZERO,
                scale: 20.0,
            },
            cut: None,
            hide_ceilings: true,
            hide_blockers,
            pictures: pictures.unwrap_or_default(),
            show_reach: true,
            drag: None,
            plan_drag: None,
            plan_layer: None,
            drag3: None,
            notice: None,
            scene_version: 1,
            last_change: None,
            file_time,
            last_poll: Instant::now(),
            trails: Vec::new(),
            frame_pending: true,
            plan_rect: None,
        }
    }

    /// A new level with a room and a player start, to begin from.
    pub fn starter() -> Level {
        let mut level = Level::new("New level", Preset::Fps);
        level.pieces.push(Piece::Room(blockout_core::level::Room {
            name: "room_1".into(),
            w: 10.0,
            d: 8.0,
            ..Default::default()
        }));
        level
            .pieces
            .push(Piece::Marker(blockout_core::level::Marker {
                name: "start".into(),
                z: 2.0,
                ..Default::default()
            }));
        level
    }

    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let level = Level::load(path)?;
        Ok(Self::new(level, Some(path.to_path_buf())))
    }

    /// A level that is in no file yet, and would be lost.
    pub fn unsaved(level: Level) -> Self {
        let mut ed = Self::new(level, None);
        ed.saved = Level::default();
        ed
    }

    pub fn dirty(&self) -> bool {
        self.level != self.saved
    }

    pub fn title(&self) -> String {
        let name = self
            .path
            .as_deref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".into());
        format!("{}{name} - Blockout", if self.dirty() { "• " } else { "" })
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }

    /// The level changed: rebuild its shapes. The checks wait for
    /// [`Editor::build_checks`].
    pub fn changed(&mut self) {
        self.built = build(&self.level);
        self.checks_old = !same_to_checks(&self.level, &self.checked);
        self.selection.retain(|n| self.level.find(n).is_some());
        let count = self.shape().map_or(0, |(_, points)| points.len());
        self.corners.retain(|i| *i < count);
        self.floors = Floors::of(&self.level);
        if let Some(shown) = &self.floor {
            // Renamed or gone: the one at its height takes its place.
            let i = self
                .floors
                .find(&shown.name)
                .unwrap_or_else(|| self.floors.at(shown.y));
            self.floor = Some(self.floors.list()[i].clone());
        }
        self.follow_selection();
        self.scene_version += 1;
    }

    /// Checks the level as it is now, on a thread of its own: a big level
    /// takes longer than a frame, and the window must not wait.
    pub fn build_checks(&mut self) {
        if let Some(running) = &mut self.checking {
            running.again = !same_to_checks(&running.level, &self.level);
            return;
        }
        let (tx, report) = channel();
        let level = self.level.clone();
        std::thread::spawn(move || {
            // Nobody listens any more once another level is open.
            let _ = tx.send(check(&level));
        });
        self.checking = Some(Checking {
            report,
            level: self.level.clone(),
            since: Instant::now(),
            again: false,
        });
    }

    /// Takes the report of checks that are done. The window calls this
    /// every frame.
    pub fn poll_checks(&mut self) {
        let Some(running) = &self.checking else {
            return;
        };
        let report = match running.report.try_recv() {
            Ok(report) => report,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.checking = None;
                self.say("The checks stopped on an error. Change something and build again.");
                return;
            }
        };
        let Some(done) = self.checking.take() else {
            return;
        };
        self.report = report;
        self.checked = done.level;
        self.checks_old = !same_to_checks(&self.level, &self.checked);
        self.scene_version += 1;
        if done.again {
            self.build_checks();
        } else {
            self.say(format!(
                "Built: {} errors, {} warnings.",
                self.report.errors(),
                self.report.warnings()
            ));
        }
    }

    /// The checks have been running long enough to say so.
    pub fn checks_are_slow(&self) -> bool {
        self.checking
            .as_ref()
            .is_some_and(|c| c.since.elapsed() > Duration::from_millis(300))
    }

    /// Runs the checks and waits for them, for tests.
    #[cfg(test)]
    pub fn finish_checks(&mut self) {
        self.build_checks();
        while self.checking.is_some() {
            self.poll_checks();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The place of the floor on screen in [`Editor::floors`]; `None` shows
    /// all of them.
    pub fn floor_shown(&self) -> Option<usize> {
        self.floors.find(&self.floor.as_ref()?.name)
    }

    /// Whether `piece` is on the floor on screen.
    pub fn on_floor(&self, piece: &Piece) -> bool {
        self.floor_shown()
            .is_none_or(|f| self.floors.of_piece(&self.level, piece) == f)
    }

    fn set_floor(&mut self, floor: Option<usize>) {
        let floor = floor.map(|i| self.floors.list()[i].clone());
        if floor != self.floor {
            self.floor = floor;
            // A cut through the other floor would hide all of this one.
            self.cut = None;
        }
    }

    /// Shows one floor, or all with `None`. Pieces on others are no longer
    /// selected.
    pub fn show_floor(&mut self, floor: Option<usize>) {
        self.set_floor(floor);
        let mut selection = std::mem::take(&mut self.selection);
        selection.retain(|n| self.level.get(n).is_some_and(|p| self.on_floor(p)));
        self.selection = selection;
        self.scene_version += 1;
    }

    /// Goes one floor up (1) or down (-1).
    pub fn step_floor(&mut self, by: isize) {
        let last = self.floors.list().len() - 1;
        let to = match self.floor_shown() {
            Some(f) => f.saturating_add_signed(by).min(last),
            None if by > 0 => 0,
            None => last,
        };
        self.show_floor(Some(to));
    }

    /// Adds a floor at `y`, or on top of the highest, and shows it.
    pub fn add_floor(&mut self, y: Option<f32>) {
        let before = self.floors.clone();
        self.seal();
        let name = String::new();
        if self.run("Add floor", vec![Command::AddFloor { name, y }]) {
            let new = self
                .floors
                .list()
                .iter()
                .position(|f| before.find(&f.name).is_none());
            self.show_floor(new);
        }
    }

    /// The names of the pieces on a floor.
    pub fn pieces_on(&self, floor: usize) -> Vec<String> {
        self.level
            .pieces
            .iter()
            .filter(|p| self.floors.of_piece(&self.level, p) == floor)
            .map(|p| p.name().to_string())
            .collect()
    }

    /// Takes a floor away, alone or with everything on it.
    pub fn remove_floor(&mut self, floor: usize, with_pieces: bool) {
        let name = self.floors.list()[floor].name.clone();
        let mut names = self.pieces_on(floor);
        // First the floor: without its rooms the level may no longer have it.
        let mut commands = vec![Command::RemoveFloor { name: name.clone() }];
        if with_pieces && !names.is_empty() {
            // Doors go with their room.
            names.retain(|n| !matches!(self.level.get(n), Some(Piece::Opening(_))));
            commands.push(Command::Delete { names });
        }
        self.seal();
        if self.run(&format!("Delete floor {name}"), commands) {
            self.say(format!("Deleted floor {name} (Ctrl+Z to undo)."));
        }
    }

    /// Goes to the floor of the selected pieces, if none is on this one.
    fn follow_selection(&mut self) {
        let Some(shown) = self.floor_shown() else {
            return;
        };
        let on: Vec<usize> = self
            .selection
            .iter()
            .filter_map(|n| self.level.get(n))
            .map(|p| self.floors.of_piece(&self.level, p))
            .collect();
        if let Some(&first) = on.first()
            && !on.contains(&shown)
        {
            self.set_floor(Some(first));
        }
    }

    /// The height a new thing at (x, z) stands at, on the floor on screen.
    pub fn ground_at(&self, x: f32, z: f32) -> f32 {
        let below = self.cut.unwrap_or(f32::INFINITY);
        match self.floor_shown() {
            Some(f) => self.floors.ground(&self.built, f, x, z, below),
            None => self.floor_at(x, z, below),
        }
    }

    /// Applies commands as one undo step. A run of the same change within
    /// a second (dragging a number) merges into one step.
    pub fn run(&mut self, label: &str, commands: Vec<Command>) -> bool {
        let now = Instant::now();
        let merge = self
            .last_change
            .as_ref()
            .is_some_and(|(l, t)| l == label && now - *t < Duration::from_millis(1200));
        let result = if merge {
            blockout_core::command::apply_all(&mut self.level, &commands)
        } else {
            self.history.apply(&mut self.level, label, &commands)
        };
        match result {
            Ok(applied) => {
                self.last_change = Some((label.to_string(), now));
                if !applied.created.is_empty() {
                    self.selection = applied.created.clone();
                }
                self.changed();
                true
            }
            Err(e) => {
                self.say(format!("{e:#}"));
                false
            }
        }
    }

    /// Ends merging: the next change starts a new undo step.
    pub fn seal(&mut self) {
        self.last_change = None;
    }

    pub fn undo(&mut self) {
        self.seal();
        if let Some(label) = self.history.undo(&mut self.level) {
            self.say(format!("Undid: {label}"));
            self.changed();
        }
    }

    pub fn redo(&mut self) {
        self.seal();
        if let Some(label) = self.history.redo(&mut self.level) {
            self.say(format!("Redid: {label}"));
            self.changed();
        }
    }

    /// Starts a drag: changes until [`Editor::end_drag`] are one undo step.
    pub fn begin_drag(&mut self, label: &str) {
        self.seal();
        self.drag = Some(Drag {
            before: self.level.clone(),
            label: label.into(),
            base: self.level.clone(),
            selection: self.selection.clone(),
            says: String::new(),
            copied: None,
        });
    }

    /// The drag that just began takes copies of the selection along, and
    /// leaves the pieces where they are.
    pub fn copy_for_drag(&mut self) {
        let copy = Command::Duplicate {
            names: self.selection.clone(),
            by: [0.0; 3],
        };
        let Some(drag) = &mut self.drag else { return };
        if let Ok(applied) = blockout_core::command::apply(&mut drag.base, &copy) {
            self.level = drag.base.clone();
            self.selection = applied.created;
            self.changed();
        }
    }

    /// The level that the drag's commands are done to.
    pub fn drag_base(&self) -> &Level {
        self.drag.as_ref().map_or(&self.level, |d| &d.base)
    }

    /// What the drag has done so far, in words, and how far it has moved.
    pub fn drag_says(&mut self, text: String, by: Option<[f32; 3]>) {
        if let Some(drag) = &mut self.drag {
            drag.says = text;
            drag.copied = by.filter(|_| drag.base != drag.before);
        }
    }

    /// The steps that things are dragged in, in metres.
    pub fn step(&self) -> f32 {
        if self.snapping { self.level.grid } else { 0.01 }
    }

    /// Takes a tool in hand.
    pub fn pick(&mut self, tool: Tool) {
        if tool == Tool::Corners && self.hand != Tool::Corners {
            self.before_corners = self.hand;
        }
        self.corners.clear();
        self.tool = tool;
        if tool.is_hand() {
            self.hand = tool;
        }
    }

    /// Starts to work on the corners of the selected piece, or is done with
    /// them.
    pub fn toggle_corners(&mut self) {
        if self.tool == Tool::Corners {
            return self.pick(self.before_corners);
        }
        // Of several, the one selected last.
        let with = |n: &&String| {
            let piece = self.level.get(n);
            piece.is_some_and(|p| !shape::points(p).is_empty())
        };
        match self.selection.iter().rev().find(with).cloned() {
            Some(name) => {
                self.select(Some(&name), false);
                self.pick(Tool::Corners);
            }
            None => {
                self.say("Select a room, block, ramp, brush or arch first: Tab shows its corners.")
            }
        }
    }

    /// The piece whose corners are worked on, and where they are.
    pub fn shape(&self) -> Option<(&Piece, Vec<Vec3>)> {
        if self.tool != Tool::Corners {
            return None;
        }
        let [name] = self.selection.as_slice() else {
            return None;
        };
        let piece = self.level.get(name)?;
        let points = shape::points(piece);
        (!points.is_empty()).then_some((piece, points))
    }

    /// Chooses corners, or with `add` turns them on or off among the chosen.
    pub fn choose_corners(&mut self, which: &[usize], add: bool) {
        if !add {
            self.corners = which.to_vec();
        } else if which.iter().all(|i| self.corners.contains(i)) {
            self.corners.retain(|i| !which.contains(i));
        } else {
            for i in which {
                if !self.corners.contains(i) {
                    self.corners.push(*i);
                }
            }
        }
    }

    /// Puts away a tool that makes pieces.
    pub fn put_down(&mut self) {
        self.tool = self.hand;
    }

    /// Sets the level to the drag's start plus `commands`.
    /// If they cannot be done it stays as it is, and this says why.
    pub fn drag_to(&mut self, commands: &[Command]) -> Option<String> {
        let drag = self.drag.as_ref()?;
        let mut next = drag.base.clone();
        if let Err(err) = blockout_core::command::apply_all(&mut next, commands) {
            return Some(err.root_cause().to_string());
        }
        if next != self.level {
            self.level = next;
            self.changed();
        }
        None
    }

    pub fn end_drag(&mut self) {
        self.snapped_to = None;
        let Some(drag) = self.drag.take() else { return };
        if drag.base == self.level {
            // Copies that went nowhere would lie unseen in the pieces.
            if drag.base != drag.before {
                self.level = drag.before;
                self.selection = drag.selection;
                self.changed();
            }
            return;
        }
        self.last_copy = drag.copied.or(self.last_copy);
        for name in &self.selection {
            if let (Some(was), Some(Piece::Brush(_))) =
                (drag.before.get(name), self.level.get(name))
                && !matches!(was, Piece::Brush(_))
            {
                let text = format!("{name} is a brush now: a {} has no such shape.", was.kind());
                self.notice = Some((text, Instant::now()));
            }
        }
        self.history.push(&drag.label, drag.before);
    }

    /// Puts everything back as it was before the drag.
    pub fn cancel_drag(&mut self) {
        let Some(drag) = self.drag.take() else { return };
        self.snapped_to = None;
        self.plan_drag = None;
        self.drag3 = None;
        self.level = drag.before;
        self.selection = drag.selection;
        self.changed();
    }

    /// A click in a view on the piece `name`, or on nothing.
    pub fn click(&mut self, name: Option<&str>, add: bool) {
        // With its corners in hand, a piece stays selected until another
        // one is clicked.
        if let Some((piece, _)) = self.shape() {
            if name.is_none_or(|n| n == piece.name()) {
                self.corners.clear();
            } else {
                self.select(name, false);
            }
            return;
        }
        self.select(name, add);
    }

    pub fn select(&mut self, name: Option<&str>, add: bool) {
        match name {
            Some(n) if add => {
                if let Some(i) = self.selection.iter().position(|s| s == n) {
                    self.selection.remove(i);
                } else {
                    self.selection.push(n.to_string());
                }
            }
            Some(n) => self.selection = vec![n.to_string()],
            None if !add => self.selection.clear(),
            None => {}
        }
        self.corners.clear();
        self.follow_selection();
        self.scene_version += 1;
    }

    /// Selects these pieces, such as the ones a problem is about, and shows
    /// their floor. The report may still name a piece just deleted.
    pub fn select_all(&mut self, mut names: Vec<String>) {
        names.retain(|n| self.level.find(n).is_some());
        self.selection = names;
        self.corners.clear();
        self.follow_selection();
        self.scene_version += 1;
    }

    /// Selects what a box was drawn around, or adds it to the selection.
    pub fn select_box(&mut self, names: Vec<String>, add: bool) {
        let mut all = if add {
            std::mem::take(&mut self.selection)
        } else {
            Vec::new()
        };
        for name in names {
            if !all.contains(&name) {
                all.push(name);
            }
        }
        self.select_all(all);
    }

    pub fn selected_indices(&self) -> Vec<usize> {
        self.selection
            .iter()
            .filter_map(|n| self.level.find(n))
            .collect()
    }

    pub fn delete_selection(&mut self) {
        if self.selection.is_empty() {
            return;
        }
        if !self.corners.is_empty() {
            return self.delete_corners();
        }
        let names = self.selection.clone();
        self.seal();
        self.run(
            &format!("Delete {}", names.join(", ")),
            vec![Command::Delete { names }],
        );
    }

    /// Takes the chosen corners out of a brush.
    fn delete_corners(&mut self) {
        let Some((Piece::Brush(b), _)) = self.shape() else {
            return self.say("Only a brush can lose corners. Move one of them and it is one.");
        };
        let (name, mut points) = (b.name.clone(), b.points.clone());
        let mut i = 0;
        points.retain(|_| {
            i += 1;
            !self.corners.contains(&(i - 1))
        });
        let fields = serde_json::json!({ "points": points });
        let fields = fields.as_object().cloned().unwrap_or_default();
        self.seal();
        let label = format!("Delete corners of {name}");
        if self.run(&label, vec![Command::Set { name, fields }]) {
            self.corners.clear();
        }
    }

    pub fn duplicate_selection(&mut self) {
        let step = (self.level.grid * 8.0).max(1.0);
        self.duplicate_by([step, 0.0, step]);
    }

    /// Copies the selection as far as the last copy was dragged: for rows of
    /// things.
    pub fn duplicate_again(&mut self) {
        match self.last_copy {
            Some(by) => self.duplicate_by(by),
            None => self.say("Shift+drag a piece first: this makes the next copy just as far on."),
        }
    }

    fn duplicate_by(&mut self, by: [f32; 3]) {
        if self.selection.is_empty() {
            return;
        }
        let names = self.selection.clone();
        self.seal();
        self.run("Duplicate", vec![Command::Duplicate { names, by }]);
    }

    /// The selected rooms.
    pub fn selected_rooms(&self) -> Vec<String> {
        let rooms = self.selection.iter();
        rooms
            .filter(|n| self.level.room(n).is_some())
            .cloned()
            .collect()
    }

    /// Opens the walls between the selected rooms.
    pub fn join_rooms(&mut self) {
        let names = self.selected_rooms();
        if names.len() < 2 {
            return self.say("Select two rooms that touch first: Shift+click adds one.");
        }
        let selection = self.selection.clone();
        self.seal();
        if self.run(
            &format!("Join {}", names.join(", ")),
            vec![Command::Join { names }],
        ) {
            // The rooms stay selected, not the new openings.
            self.select_all(selection);
            self.say("Joined: they are one space now.");
        }
    }

    /// Makes the grid finer or coarser: half or twice the step.
    pub fn change_grid(&mut self, by: f32) {
        let grid = (self.level.grid * by).clamp(0.0625, 8.0);
        self.set_grid(grid);
    }

    pub fn set_grid(&mut self, grid: f32) {
        if grid != self.level.grid {
            let name = None;
            let grid = Some(grid);
            self.run("Change the grid", vec![Command::Level { name, grid }]);
        }
    }

    pub fn nudge(&mut self, by: [f32; 3]) {
        if let Some((piece, points)) = self.shape()
            && !self.corners.is_empty()
        {
            let name = piece.name().to_string();
            let corners = self.corners.iter().map(|&i| points[i].to_array()).collect();
            self.run(
                "Nudge corners",
                vec![Command::MoveCorners { name, corners, by }],
            );
            return;
        }
        if self.selection.is_empty() {
            return;
        }
        let names = self.selection.clone();
        self.run("Nudge", vec![Command::Move { names, by }]);
    }

    /// The box around the selection, or the whole level.
    pub fn focus_box(&self) -> Option<Aabb> {
        let mut b: Option<Aabb> = None;
        for n in &self.selection {
            if let Some(p) = self.level.get(n)
                && let Some(pb) = piece_bounds(&self.level, p)
            {
                b = Some(b.map_or(pb, |a| a.union(&pb)));
            }
        }
        b.or(self.built.bounds)
    }

    /// The top of whatever is under (x, z) below `below`, or 0.
    pub fn floor_at(&self, x: f32, z: f32, below: f32) -> f32 {
        self.built
            .solids
            .iter()
            .filter(|s| s.role.collides())
            .filter_map(|s| s.shape.top_at(x, z))
            .filter(|&t| t <= below + 0.01)
            .fold(0.0, f32::max)
    }

    pub fn save(&mut self) -> anyhow::Result<()> {
        let Some(path) = self.path.clone() else {
            anyhow::bail!("no file name yet");
        };
        self.save_as(&path)
    }

    pub fn save_as(&mut self, path: &Path) -> anyhow::Result<()> {
        self.pictures.save(&self.level, path, false)?;
        self.level.save(path)?;
        self.pictures = Pictures::beside(path);
        self.path = Some(path.to_path_buf());
        self.saved = self.level.clone();
        self.file_time = modified(path);
        self.say(format!("Saved {}", path.display()));
        Ok(())
    }

    /// Reloads the file if something else (the command line, an AI agent,
    /// a text editor) changed it. The reload is one undo step.
    pub fn poll_file(&mut self) -> bool {
        if self.last_poll.elapsed() < Duration::from_millis(400) {
            return false;
        }
        self.last_poll = Instant::now();
        let Some(path) = self.path.clone() else {
            return false;
        };
        let now = modified(&path);
        if now.is_none() || now == self.file_time {
            return false;
        }
        self.file_time = now;
        match Level::load(&path) {
            Ok(level) if level != self.level => {
                self.seal();
                let before = std::mem::replace(&mut self.level, level);
                self.history.push("Changed on disk", before);
                self.saved = self.level.clone();
                self.changed();
                self.say("The file changed on disk and was reloaded (Ctrl+Z to undo).");
                true
            }
            Ok(_) => false,
            Err(e) => {
                self.say(format!(
                    "The file changed on disk but could not be read: {e:#}"
                ));
                false
            }
        }
    }

    /// Whether the views show pieces of this role.
    pub fn shows(&self, role: Role) -> bool {
        role != Role::Blocker || !self.hide_blockers
    }

    pub fn piece_at_plan(&self, x: f32, z: f32) -> Option<String> {
        // Markers and notes first, then the smallest piece under the point,
        // so a block on a room's floor wins over the room.
        let p = Vec3::new(x, 0.0, z);
        let mut best: Option<(f32, String)> = None;
        for piece in &self.level.pieces {
            let Some(b) = piece_bounds(&self.level, piece) else {
                continue;
            };
            if self.cut.is_some_and(|c| b.min.y >= c) || !self.on_floor(piece) {
                continue;
            }
            if piece.role().is_some_and(|r| !self.shows(r)) {
                continue;
            }
            // The box around these is larger than they are.
            if let Piece::Brush(q) = piece
                && Hull::new(&q.corners()).is_none_or(|h| h.column(x, z).is_none())
            {
                continue;
            }
            let inside = p.x >= b.min.x && p.x <= b.max.x && p.z >= b.min.z && p.z <= b.max.z;
            if !inside {
                continue;
            }
            let mut area = b.size().x * b.size().z;
            match piece {
                Piece::Marker(_) | Piece::Lamp(_) | Piece::Note(_) => area *= 0.01,
                Piece::Opening(_) => area *= 0.05,
                Piece::Room(r) => {
                    // A room is picked on its walls or empty floor only.
                    area += r.w * r.d * 10.0;
                }
                _ => {}
            }
            if best.as_ref().is_none_or(|(a, _)| area < *a) {
                best = Some((area, piece.name().to_string()));
            }
        }
        best.map(|(_, n)| n)
    }

    /// The piece a 3D ray hits first.
    pub fn piece_at_ray(&self, origin: Vec3, dir: Vec3) -> Option<String> {
        let mut best: Option<(f32, usize)> = None;
        if let Some((i, t)) = self.built.ray(origin, dir, |s| self.shows(s.role)) {
            best = Some((t, self.built.solids[i].piece));
        }
        for (i, piece) in self.level.pieces.iter().enumerate() {
            if !matches!(
                piece,
                Piece::Marker(_)
                    | Piece::Lamp(_)
                    | Piece::Note(_)
                    | Piece::Opening(_)
                    | Piece::JumpPad(_)
                    | Piece::Teleporter(_)
            ) {
                continue;
            }
            if let Some(b) = piece_bounds(&self.level, piece)
                && let Some(t) = b.ray(origin, dir)
                && best.is_none_or(|(bt, _)| t < bt + 0.05)
            {
                best = Some((t, i));
            }
        }
        best.map(|(_, i)| self.level.pieces[i].name().to_string())
    }
}

/// Whether the checks would say the same about both. Notes, lamps, names of the
/// level and its floors, and the grid do not matter to them.
fn same_to_checks(a: &Level, b: &Level) -> bool {
    let checked = |p: &&Piece| !matches!(p, Piece::Note(_) | Piece::Lamp(_));
    let pieces = a.pieces.iter().filter(checked);
    a.player == b.player && pieces.eq(b.pieces.iter().filter(checked))
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

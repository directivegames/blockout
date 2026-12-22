# Blockout tool plan

This is the plan written before the first prototype, kept for its reasons. The name was settled as
Blockout. What the prototype has so far is in [README.md](../README.md) and [CHANGELOG.md](../CHANGELOG.md).

A desktop app for building game levels out of simple shapes (a "blockout") and testing them by playing
them right away. People use it through its window. AI agents use the same features through a command
line and an MCP server (a standard way for agents such as Claude Code or Codex to call a program's
tools). Everything it can show on screen it can also draw to an image without a window ("headless"),
so an agent or a build server can see the level too.

It is built like grit, periscope and model-viewer: a Cargo workspace from the `rust-desktop-app`
template, with installers, self-update and releases from `dg-app-kit`.

## 1. The workflow

The tool is built around this order of work. Each step can be repeated at any time.

| # | Step | What you do | What the tool gives you |
| --- | --- | --- | --- |
| 1 | Pick the player's sizes | Choose a preset (first person, third person, platformer) and adjust: height, width, walk and run speed, jump, step height, steepest slope | A test room that shows these sizes: a door, a corridor, the highest jump, the widest gap, low and high cover. Every later check uses the same numbers |
| 2 | Draw the floor plan | In the top-down view, draw rooms and corridors on a grid. Each room has a floor height and a ceiling height | Walls, floors and ceilings are built from the plan. Rooms that touch share one wall |
| 3 | Connect the spaces | Put doors, windows and holes on walls and floors. Add stairs, ramps and ledges between heights | Openings are sized to fit the player. Stairs get the right number of steps for their height |
| 4 | Add gameplay | Place blocks for cover and obstacles, and markers: player start, goal, checkpoints, enemy spots, pickups | Every shape gets a colour by its role (floor, wall, cover, climbable, danger), so the level reads at a glance |
| 5 | Play it | Press P and walk the level as the player, at the player's real size and speed | A timer, the path you took drawn on the floor afterwards, and notes you can drop where you stand |
| 6 | Run the checks | Press C, or let them run after every change | A list of problems: places the player cannot reach, gaps too wide to jump, doors too narrow, steps too tall. Click one to fly to it |
| 7 | Review and change | Read the notes and problems, move things, play again | Undo for every change, including those an AI made. A picture of what changed between two versions |
| 8 | Hand it over | Export when the layout is settled | A glTF model (a common 3D file format that Unreal, Unity, Godot and Blender all read) with every piece named, and a file with every marker's place |

## 2. What a level is made of

A level is a list of pieces. Each piece is described by a few numbers (where it is, how big, what it
is for), not by its triangles. The tool builds the 3D shapes from those numbers. That keeps the file
small, easy to read and easy for an AI to change.

| # | Piece | What it is described by |
| --- | --- | --- |
| 1 | Room | Floor outline on the grid, floor height, ceiling height (or open to the sky), wall thickness |
| 2 | Block | A box: position, size, turn |
| 3 | Ramp | A sloped block: position, size, which way it rises |
| 4 | Stairs | Start, end, width. The step count follows from the height and the player's step height |
| 5 | Pillar | A cylinder: position, radius, height |
| 6 | Opening | A door, window or hole: which wall or floor, where along it, size (defaults from the player's sizes) |
| 7 | Marker | Player start, goal, checkpoint, enemy spot, pickup, camera spot. A position, a facing and a name |
| 8 | Note | A review comment pinned to a place in the level, with who wrote it |
| 9 | Group | A named set of pieces placed many times (for example a cover set). Changing the original changes every copy |

Every piece also has:

| # | Field | Meaning |
| --- | --- | --- |
| 1 | Name | A short readable id such as `hall` or `door_hall_east`, unique in the level, so people and AI can refer to it |
| 2 | Role | Floor, wall, low cover, high cover, climbable, danger, invisible wall, decoration (no collision). Sets its colour and how the player and the checks treat it |
| 3 | Floor level | Which storey it belongs to, so the top-down view can show one storey at a time |

Rules for editing:

| # | Rule |
| --- | --- |
| 1 | Everything snaps to a grid. Sizes are in metres. Default grid: 0.25 m, with a heavier line every metre |
| 2 | Every number can be typed into the side panel, not only dragged |
| 3 | Duplicate, mirror and repeat (place n copies in a row) work on any selection |
| 4 | No free-form modelling of points and edges in the first version. If a shape is needed that the pieces cannot make, that is a sign it belongs in the art stage |

## 3. Playing the level

| # | Feature | Detail |
| --- | --- | --- |
| 1 | Start | P plays from the player start. Shift+P plays from where the camera is. Ctrl+P, or Esc and then Stop playing, returns to editing with the camera where you were |
| 2 | Controls | WASD to move, mouse to look, Space to jump, Ctrl to crouch, Shift to run, F to fly through walls, V to switch first and third person |
| 3 | True size | The player's height, width, speeds, jump and step height come from step 1 of the workflow, the same numbers the checks use |
| 4 | On screen | Speed, a timer from start to goal, and the name of the room you are in |
| 5 | Path trail | Each run is recorded. Afterwards it is drawn on the floor, coloured by speed, with the time. Several runs can be compared |
| 6 | Notes | N drops a note where you are looking, then you type it. It shows up in the editor and in the notes list |
| 7 | Jump reach | In the editor, selecting a ledge shows where a player can jump to from it |

Player movement uses Rapier's character controller (Rapier is a Rust physics library; its
`KinematicCharacterController` already handles stairs, slopes and staying on the ground).

## 4. Checks

| # | Check | What it finds |
| --- | --- | --- |
| 1 | Reach | Whether the player can get from the start to the goal, and to every other marker, by walking, climbing steps, dropping and jumping. Shows the route, or the first place where it breaks |
| 2 | Jumps | Gaps too wide to jump, ledges too high to jump onto |
| 3 | Steps and slopes | Steps taller than the step height, slopes steeper than the player can climb |
| 4 | Fit | Doors and corridors narrower than the player plus a margin, ceilings too low to stand or jump |
| 5 | Loose pieces | Pieces floating in the air, pieces overlapping, pieces outside the level's bounds |
| 6 | Falls | Edges where the player can fall out of the level with no floor and no danger area below |
| 7 | Markers | Markers inside walls or not standing on a floor |
| 8 | Numbers | Floor area per room, length of the route from start to goal, and the time it takes at walking speed |

How "Reach" works: the level is cut into small cells about the player's width. The tool marks the cells
a player can stand in, then spreads out from the start following the walk, step, drop and jump rules.
This is simple and dependable for levels built on a grid. A headless player (see section 5, command
`play`) can then run a route for real to confirm a jump the cell map is unsure about.

## 5. How AI uses it

Everything below uses one list of commands kept in the core of the app. The buttons in the window, the
undo history, the command line and the MCP server all call the same commands, so they never drift
apart.

The level file is `<name>.blockout.json`: plain JSON, pieces in a fixed order, short names, so a
change shows up as a small, readable difference in git. The app ships a description of the format
(a JSON Schema) so agents and editors can check a file before using it.

Command line (`blockout-cli`):

| # | Command | What it does |
| --- | --- | --- |
| 1 | `new <file> --preset fps` | Make an empty level with a player-size preset |
| 2 | `edit <file> <commands.json>` | Apply a list of edits (add a room, move a piece, cut a door, place a marker...). Prints the names of new pieces and any new problems |
| 3 | `describe <file>` | A short text summary: rooms with their sizes and heights, what connects to what, the markers |
| 4 | `check <file> --json` | Run the checks and print the problems |
| 5 | `render <file> --view plan --out a.png` | Draw an image. Views: `plan` (top-down, one storey, every piece labelled with its name), `iso` (angled overview), `player:<marker>` (what the player sees from a marker), `camera:<name>`. Extras: problems, path trails, notes |
| 6 | `diff <old> <new> --out d.png` | Draw what changed between two versions: added pieces in green, removed in red, moved in yellow |
| 7 | `play <file> --route route.json` | Run a headless player along a list of points. Reports where it got stuck or fell, and the time taken |
| 8 | `export <file> --gltf out.glb` | Export the level for a game engine |
| 9 | `schema` | Print the file format description |
| 10 | `mcp` | Start the MCP server: the commands above as tools for an AI agent. `render` and `diff` return the image itself, so the agent can look at it |

Working together live: when the app has the same file open, the command line and the MCP server send
their edits to the running app instead of the file. You see the change at once, and each one is an
undo step labelled with what the AI did. When the app is not running, they edit the file, and the app
reloads it when it next sees it change.

## 6. Headless rendering

| # | Part | How |
| --- | --- | --- |
| 1 | 3D views | Drawn with wgpu (the Rust graphics library the app uses) into an image instead of a window, the same way model-viewer's `--screenshot` works. On a machine without a graphics card it falls back to a software one (WARP on Windows, lavapipe on Linux), so it works on build servers and cloud agents |
| 2 | Top-down plan | Drawn on the CPU as PNG or SVG. Needs no graphics card at all, and is the fastest view for an agent to read |
| 3 | Same look | Fixed camera presets and fixed image sizes, so two images of the same view can be compared between versions |
| 4 | Style | Flat colours by role, grid lines on every surface (every metre and every 0.25 m) so the scale is always readable, a soft sun shadow, outlined edges, name labels on request |

## 7. How it is built

Made from the `rust-desktop-app` template. The window is a 3D scene with panels around it, so it uses
the template's 3D option: egui (a Rust library for panels and buttons) on winit and wgpu, the same as
model-viewer.

| # | Crate | Job |
| --- | --- | --- |
| 1 | `blockout-core` | The level data, the file format, the command list, undo, building shapes from pieces, player sizes, the checks and the reach map. No window and no graphics card. Most tests live here |
| 2 | `blockout-sim` | Player movement with Rapier, shared by the play mode and the headless player |
| 3 | `blockout-render` | Drawing with wgpu, into a window or an image: the grid look, role colours, trails, problem markers, labels |
| 4 | `blockout` | The app: editor, top-down and 3D views side by side, side panel, problems and notes lists, play mode |
| 5 | `blockout-cli` | The command line and the MCP server. A separate console program, so its output always reaches the terminal and the agent |
| 6 | `xtask`, `platform/` | Installers and releases, as in the template (`dg-dist`, `dg-update`) |

Notes:

| # | Note |
| --- | --- |
| 1 | `dg-ui` (themes, zoom, window place) is for GPUI apps. Like model-viewer, this app does its own zoom keys and window place in egui |
| 2 | Platforms: Windows and macOS (Apple silicon), as in the template. Linux for the command line only, so headless use works on servers |
| 3 | Tests: unit tests in `blockout-core`; movement tests in `blockout-sim` (the player can climb stairs built with the default sizes and cannot clear a gap wider than its jump); image tests that render fixed levels headless and compare them with saved images |

## 8. Milestones

Each milestone ends in something usable.

| # | Milestone | What it adds | Done when |
| --- | --- | --- | --- |
| 1 | Start | Scaffold from the template with the egui option, CI on Windows and macOS, an empty window with a grid, `--screenshot` | CI passes and the empty app installs from a test release |
| 2 | Level files | `blockout-core`: pieces, file format, command list, undo, building shapes for rooms, blocks, ramps, stairs, pillars and openings. `blockout-cli`: `new`, `edit`, `describe`, `schema`, `render --view plan` | An AI agent builds a three-room level from the command line and reads it back as a plan image |
| 3 | 3D view | `blockout-render`: the 3D look, a camera to orbit and fly, headless `render` for the 3D views | The level from milestone 2 renders in the window and headless, on a machine with a graphics card and on a software one |
| 4 | Editor | Select, move and resize with snapping; draw rooms in the top-down view; side panel; groups; save and reload | A person blocks out a small level without touching the command line |
| 5 | Play | `blockout-sim`, play mode, on-screen info, path trails, notes, jump reach | A person walks the level at true size and leaves notes |
| 6 | Checks | All checks in section 4, the reach map, the problems list, the headless player (`play`) | Every check has a test level that trips it, and the start-to-goal route is shown |
| 7 | AI link | MCP server, live link to the running app, `diff` | An agent changes the open level while a person watches, and the person undoes it |
| 8 | Hand over | glTF export with names and roles, marker file, release v0.1 | The export opens in Blender and Unreal with every piece named |

## 9. Not in the first version

| # | Left out | Why |
| --- | --- | --- |
| 1 | Free-form modelling | It turns a blockout tool into a modelling tool. Blender and the engines already do this |
| 2 | Textures, lights, art | A blockout is about layout, not looks. (Materials and lamps came later, for levels brought in from a game) |
| 3 | Hills and outdoor ground | Can come later as a ground piece with a height map. First versions focus on built spaces |
| 4 | Curved walls | Can come later as a room outline with arcs |
| 5 | Enemy behaviour | Markers show where enemies go. Making them move belongs in the game engine |
| 6 | Engine plug-ins | Export to glTF first. Plug-ins that turn markers into engine objects can follow once one engine is chosen |

## Questions for you

| # | Question | Default if you have no preference |
| --- | --- | --- |
| 1 | What should the app be called? | `blockout` as a working name |
| 2 | What kind of game is it for first: first-person shooter, third-person action, platformer? It sets the default player sizes and the camera | First person, with the others as presets |
| 3 | Which engine should the export work with first: Unreal, Unity or Godot? | Plain glTF that all of them read |
| 4 | Where does the repo live, and will it be public? Self-update only works once the releases are public | `directivegames/<name>`, private until the first release |
| 5 | Should the command line build for Linux from the start, for cloud agents and build servers? | Yes |

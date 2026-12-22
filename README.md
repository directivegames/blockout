# Blockout

[![CI](https://github.com/directivegames/blockout/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/directivegames/blockout/actions/workflows/ci.yml?query=branch%3Amain)

Build game levels from simple shapes and test them by playing them, by hand or through AI agents. For Windows and macOS.

A blockout (or greybox) is the first, rough version of a level: plain boxes for rooms, ramps, stairs and cover, so you can find out whether the layout plays well before anyone makes art for it. Blockout is a tool for just that step.

![The editor: the tree of floors and pieces, the level in 3D and from above, and the settings](docs/images/editor.png)

![Playing the level from behind the player, with sunlight, soft shadows and the map in the corner](docs/images/play.png)

## Download

Get the latest version from the [releases page](https://github.com/directivegames/blockout/releases/latest).

| | |
| --- | --- |
| **Windows** 10 or 11 (64-bit) | Run `blockout-<version>-windows-x64-setup.exe`. Install just for you, or for all users. |
| **macOS** 11 or later (Apple silicon only) | Open `blockout-<version>-macos-arm64.dmg` and drag Blockout to Applications. |

The Mac app is signed by Directive Games and checked by Apple. The Windows setup is not signed yet, so SmartScreen may warn you the first time: choose **More info**, then **Run anyway**.

To build it yourself, see [docs/development.md](docs/development.md).

## How it works

1. **Rooms first.** Draw rooms from above. A room comes with its floor and walls; rooms that touch share one wall. Cut doors and windows into walls.
2. **Then the pieces inside.** Blocks, ramps, stairs, pillars, holes in floors, each with a role: floor, wall, cover, climbable, danger, water, blocker or decoration. For shapes these cannot make, there are free-form solids and arches. Lifts, jump pads and teleporters carry the player.
3. **Mark the points that matter.** Where the player starts, the goal, checkpoints, enemy and pickup spots, camera spots.
4. **Check.** Press Build (Ctrl+B) and Blockout works out where the player can stand, walk, step up, drop and jump to, using the player's real size, speed and jump. It flags places the player cannot reach, doors too narrow or too low, ceilings too low, slopes too steep, gaps too wide to jump, stairs that run into a ceiling, places with no way out, and pieces floating in the air, and says what is in the way and what would help. It draws the route from the start to the goal.
5. **Play.** Press P and walk the level as the player, with real movement physics. Your path is drawn on the map afterwards. Press N while playing to leave a note where you stand.
6. **Hand it on.** Export the level to glTF (`.glb`), which Unreal, Unity, Godot and Blender all open.

Everything is kept in one text file, `name.blockout.json`, one piece per line, so it is easy to read, compare and keep in git.

## The app

To start with a finished level, download [demo.blockout.json](examples/demo.blockout.json) and open it with File > Open.

The window shows the level in 3D and from above, side by side. The shelf over the 3D view has the tools, each with a picture of what it does, its name and its key; rest the mouse on one to read more. The tree at the right lists the floors, the pieces on each, and the doors and windows of each room; the selected piece's settings are under it; problems and notes are at the bottom, numbered as on the map.

| Do this | To |
| --- | --- |
| Click; Shift+click | select; add to the selection |
| Drag from empty space, or from the floor of a room | draw a box to select what it touches |
| Q, W, E, R | select only, move, rotate, scale: the selection gets handles for it, in both views |
| W, then drag an arrow, or the piece itself | move it (it snaps to the grid) |
| E, then drag the ring | turn it: boxes, stairs and rooms with their doors by 90°, brushes, arches, pillars, lamps and markers by 15° |
| R, then drag a bar, or the middle | make one side larger, or all of them |
| Tab, with a piece selected | show its corners and sides; Tab again when done |
| With the corners shown: drag a square, a round dot | move a corner; push or pull a side |
| With the corners shown: click, Shift+click, draw a box | choose corners, to drag them together or nudge them with the arrow keys |
| J, with rooms selected that touch | join them: the wall between them opens. This is how to make an L-shaped room |
| Shift+drag | copy instead of move |
| Ctrl+Shift+D | copy again, as far on as the last copy |
| Hold V while dragging | snap to the corners of other pieces |
| Hold X while dragging | leave the grid (or keep to it, with Snap to grid off) |
| [ and ] | a finer, a coarser grid |
| Esc while dragging | put it back |
| From above: drag a square handle | resize |
| From above: right-drag or Alt+drag, mouse wheel | move the view, zoom |
| In 3D: Alt+drag | turn the view around the level |
| In 3D: hold the right button and use WASD, Q, E | fly (Shift: faster) |
| Arrow keys, Page Up, Page Down | nudge by one grid step (Shift: 1 m) |
| Page Up, Page Down with nothing selected | go one floor up or down |
| In the tree: click, double-click | go to a piece or a floor; also frame it |
| In the tree: arrow keys, Enter | walk it, open and close lines; frame what you are at |
| In the tree: right-click, Delete | the menu; delete a piece or a floor |
| Pick a tool on the shelf, then drag from above | draw a room, block, ramp, stairs or hole (Shift+R, B, G, T; O for a door) |
| Lamp tool, then click from above | hang a lamp, 2.5 m above the floor |
| Door tool, then click a wall from above | cut a door |
| From above: drag the round handle of a jump pad, teleporter or lift | set where it takes the player |
| Ctrl+Z, Ctrl+Y | undo, redo |
| Ctrl+D, Delete | duplicate, delete |
| 1, 2, 3 | both views, 3D only, top only |
| Drag the bar between the views | give one more room (double-click: even) |
| F | frame the selection |
| Ctrl+B | build: check the level as it is now |
| P, Shift+P | play from the start marker, or from where the 3D view looks |
| F3 | show or hide the FPS counter |
| F4 | turn materials on or off |
| Alt or F10; Alt and a first letter | open the menus, or one of them (then arrow keys, Enter, Esc) |
| F1 | all keys |

While playing: WASD to move, the mouse to look, Space to jump, Shift to run, Ctrl to crouch, F to fly, V for a view from behind, M to hide or show the map, L to turn the realistic light off or on, F4 to turn materials off or on, N to drop a note. Esc frees the mouse; Esc again, or a click in the view, takes it back. Going to another window frees it too, and does not stop playing. To stop playing, press Ctrl+P, or Esc and then the Stop playing button.

Playing shows the level in daylight: a sun with shadows, darker corners, and surfaces that take the light as real ones do. L goes back to the plain look, which draws faster. From behind you see a mannequin as tall as the level's player. It stands, walks, runs, crouches, jumps and lands as you do, and sets its feet on the steps it climbs.

The map in the corner shows the floor you are on, north up, with you in the middle and an arrow for where you look. The star is the goal: it stays at the edge while the goal is off the map, and an arrow beside it means the goal is on a floor above or below.

The palette button at the right of the status bar, or View > Theme…, picks the colours: light or dark as your system is, or one of 20 themes, the same as in the other Directive Games apps. The arrow keys show each theme as you reach it, Enter keeps it, and Esc goes back.

Blockout looks for a new version when it starts and every few hours. The left of the status bar offers it: Update downloads it, and Restart to update installs it and opens your level again. It asks first if you have unsaved changes. Help > Check for Updates… looks right away.

The FPS counter (F3, or View > Show FPS, turns it off and on) shows how many frames a second the window draws, the longest time between two frames in the last few seconds, and how long the app works on each frame. Each bar in its graph is one frame: green keeps up with a 60 Hz screen, amber and red are stutters.

### Building

Both views follow every edit at once. The checks (where the player can go, the route and the problems) run only when you ask: press Build at the top right, or Ctrl+B. After a change a yellow NOT BUILT banner lies across the top of the views (a click on it builds too), and the old results fade until you build again. Opening a level checks it once.

### Levels with more than one floor

![A level with three floors: the tree lists them, the view from above shows the ground floor, and the strip under it shows all three from the side](docs/images/floors.png)

The tree holds the level's floors, the highest first, with their pieces under them. Click a floor to work on it: the view from above shows only that floor, and new pieces go there. The floor below shows as dashed outlines. Click "Floors", the top line, to see everything at once. The floor you are on is underlined.

- **+ Floor** adds a floor on top or underneath. With nothing selected, the panel on the right renames the floor or changes its height; its pieces move with it.
- To delete a floor, right-click it: alone (its pieces stay, and count as on the floor below) or with everything on it. The Delete key deletes it alone.
- A piece belongs to the highest floor that is not above it, so moving a piece up can put it on the next floor. A level without a floor list gets one from the heights of its rooms.
- Stairs drawn where there is a floor above reach up to it. Cut a hole in the upper floor over them with the Hole tool, so the player can get through.
- The strip under the view from above shows all floors from the side. Click one to go to it.

A level can have materials: pictures on its pieces, such as stone or metal. The Materials button under the menu (or F4) switches between them and the plain colours, and Blockout remembers it. Select a piece to pick another material for it. The pictures are in a `textures` folder beside the level file, so keep the two together. The view from above, lifts, and the `.glb` export stay in plain colours.

A level can have lamps. The Lamp tool hangs one, and its settings are its colour, its brightness one metre away, and its beam: 0 shines all around, and more is a cone, such as 60° for a spotlight. A lamp shows its light when you play with the realistic light. Walls and furniture throw soft shadows of it, and lit walls and floors throw a little light back, so a shadow is not black. Things thinner than 0.4 m, such as bars, throw no shadow of a lamp. The checks name closed rooms that no light gets to. Blockout works the light out when you start to play, which takes up to a few seconds in a very large level. In a level without lamps there is daylight everywhere.

"Cut plan at" under the menu hides what is above a height in the view from above, to see under a ledge or a bridge.

### Shapes, lifts, jump pads and teleporters

- **Brush** makes a solid you shape yourself: press Tab and drag its corners, in 3D or from above. It can have slanted sides, but no dents; use two for an L.
- **Arch** makes a curved sheet, for arches, pipes and bent walls. Press Tab to drag the points it is pulled toward.
- **Lift** goes to and fro between two places, and carries who stands on it.
- **Jump pad** throws the player. The round handle is the top of the throw; the plan shows the way there.
- **Teleporter** puts the player somewhere else, facing the way you choose.
- **Water** is a role for a block or a brush: the player swims in it (Space goes up).
- **Spawn** marks places where players appear in a game with many. Playing starts at the start marker, and goes on at the next spawn when you die.

The checks know all of these: the route may take a lift, and a jump pad that throws the player where there is nothing to land on is a problem.

### Levels of Quake III Arena

File > Import Quake III level… turns a level of that game into a Blockout level, to walk through it, measure it and learn from it. It reads finished levels (`.bsp`), the level editor's files (`.map`), and the game's `.pk3` files, which hold many levels: pick one from the list. You can also drop such a file on the window. Blockout has none of the game's levels in it: you need your own copy of the game, where they are in `baseq3/pak0.pk3`.

You get the solid shapes, curves, water, lava, jump pads, teleporters, lifts, the places where players appear, and the items by name, with a player as big and as fast as the game's (the "Arena shooter" preset). Finished levels bring their materials too: the pictures lie on the walls and floors as in the game, and flames, grates and banners show. So do their lamps: they light the level when you play, as do the panels, lava and slime that glow in the game. Saving the level puts the pictures beside it. They belong to the game, so do not share them. The game's sky, the colour of its sunlight, its sounds and its 3D models are left out, doors are left open, turning parts stand still, and swinging parts are gone.

These levels have many invisible walls, which smooth the way for the player. Blockout keeps them as blockers and hides them at first: View > Hide blockers shows them. The checks and the computer player find their way to nearly all items and spawns, but not to all: some need a trick, such as boarding a platform as it sweeps past.

The levels belong to their makers. Keep converted ones to yourself unless their licence lets you share them.

When another program changes the open file (the command line, an AI agent, a text editor), the window reloads it. Ctrl+Z takes the reload back.

## The command line

`blockout-cli` does everything without a window. It is what scripts and AI agents use. The Windows setup puts `blockout-cli.exe` next to the app: `%LOCALAPPDATA%\Programs\blockout`, or `C:\Program Files\blockout` when installed for all users. The Mac app does not include it yet; build it with `cargo build --release -p blockout-cli`.

| Command | What it does |
| --- | --- |
| `new <file> [--preset fps\|third_person\|platformer\|arena]` | start a level |
| `edit <file> [commands.json \| --cmd '<json>'] [--dry-run]` | change it (see `format` for the commands) and say what the checks think of the change |
| `checkpoint <file> [list \| save [<name>] \| restore <name> \| undo]` | keep the level to go back to, go back, or take back the last change made by `edit`, `new` or `restore`. The copies are in a folder `.checkpoints` beside the file, which git leaves out |
| `describe <file> [--names <name,name>] [--near <piece \| x,y,z> [--radius <m>]]` | the level in words: rooms, doors, what is where. With `--names` or `--near`, only those pieces, with all their fields |
| `check <file> [--json]` | the problems, numbered, and the route; fails (exit code 1) on errors |
| `render <file> --out a.png [--view plan\|top\|iso\|eye\|eye:<marker>\|camera:<marker>\|room:<name>\|at:<x,y,z>x,y,z>] [--floor <name>] [--light] [--no-materials]` | a picture; `plan` needs no graphics card, and `--floor` draws one floor of it. `room:` looks into a room from its best corner, `at:` looks from one point toward another, and `--light` shows it as play mode does |
| `diff <old> <new> --out d.png` | what changed, drawn on the map |
| `play <file> [--route r.json] [--from <marker \| x,y,z>] [--out trail.png]` | a computer player runs the route with real physics; fails if it does not finish. When it gets stuck or loses time, it says where and which piece was in its way |
| `play <file> --to <marker,marker\|all>` | one run from the start to each of these markers; fails if one is not reached |
| `import <file \| folder> --out <file \| folder> [--map <name>] [--force]` | turn levels of Quake III Arena into level files: one, or all in a `.pk3` or a folder |
| `export <file> --out level.glb` | glTF for game engines |
| `format [<name,name>]` | the file format and the edit commands in words, or only of these: `room`, `stairway`, `set`... |
| `schema` | the same as JSON Schema, for programs |
| `mcp` | serve all of the above to AI agents (see below) |

`describe`, `check`, `render` and `play` take `--try '<json>'` (or `--try commands.json`): edit commands done to a copy first. You see what they would do, and the file stays as it is.

## Using it with AI agents

`blockout-cli mcp` is an MCP server: AI coding agents (Claude Code, Codex, Cursor and others) can use it as a set of tools. Point the agent at the program, for example in Claude Code on Windows:

```powershell
claude mcp add blockout -- "$env:LOCALAPPDATA\Programs\blockout\blockout-cli.exe" mcp
```

The agent can then create a level, edit it, check it, look at it from any angle (it gets the pictures), play it, and see what changed since it started. It places things by naming a room instead of working out coordinates, builds rooms beside rooms, and gets the checks and a test run back with each edit. It can try a change without saving it, look at every floor or every room in one call, keep checkpoints to go back to, and undo its last edits. Common groups, such as stairs with their hole and rails, or a torch with its lamp, take one command. With the app open on the same file, you watch the agent work and can step in, or undo what it did.

## Licence

Blockout is free to use under the [MIT](LICENSE-MIT) or the [Apache 2.0](LICENSE-APACHE) licence, whichever you prefer.

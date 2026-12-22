# Blockout

Build game levels from simple shapes and test them by playing them, by hand or through AI agents.

A blockout (or greybox) is the first, rough version of a level: plain boxes for rooms, ramps, stairs and cover, so you can find out whether the layout plays well before anyone makes art for it. Blockout is a tool for just that step.

## How it works

1. **Rooms first.** Draw rooms from above. A room comes with its floor and walls; rooms that touch share one wall. Cut doors and windows into walls.
2. **Then the pieces inside.** Blocks, ramps, stairs, pillars, holes in floors, each with a role: floor, wall, cover, climbable, danger, blocker or decoration.
3. **Mark the points that matter.** Where the player starts, the goal, checkpoints, enemy and pickup spots, camera spots.
4. **Check.** After every change Blockout works out where the player can stand, walk, step up, drop and jump to, using the player's real size, speed and jump. It flags places the player cannot reach, doors too narrow or too low, ceilings too low, slopes too steep, gaps too wide to jump, and pieces floating in the air. It draws the route from the start to the goal.
5. **Play.** Press P and walk the level as the player, with real movement physics. Your path is drawn on the map afterwards. Press N while playing to leave a note where you stand.
6. **Hand it on.** Export the level to glTF (`.glb`), which Unreal, Unity, Godot and Blender all open.

Everything is kept in one text file, `name.blockout.json`, one piece per line, so it is easy to read, compare and keep in git.

## The app

```powershell
cargo run --release -p blockout -- examples/demo.blockout.json
```

The window shows the level in 3D and from above, side by side. Pieces are listed on the left; the selected piece's settings are on the right; problems and notes are at the bottom, numbered as on the map.

| Do this | To |
| --- | --- |
| Click; Shift+click | select; add to the selection |
| Drag a piece | move it (it snaps to the grid) |
| From above: drag a square handle | resize |
| From above: right-drag, mouse wheel | move the view, zoom |
| In 3D: drag empty space | turn the view around the level |
| In 3D: hold the right button and use WASD, Q, E | fly (Shift: faster) |
| Arrow keys, Page Up, Page Down | nudge by one grid step (Shift: 1 m) |
| Pick a tool on the toolbar, then drag from above | draw a room, block, ramp, stairs or hole |
| Door tool, then click a wall from above | cut a door |
| Ctrl+Z, Ctrl+Y | undo, redo |
| Ctrl+D, Delete | duplicate, delete |
| 1, 2, 3 | both views, 3D only, top only |
| F | frame the selection |
| P, Shift+P | play from the start marker, or from where the 3D view looks |
| F1 | all keys |

While playing: WASD to move, the mouse to look, Space to jump, Shift to run, Ctrl to crouch, F to fly, V for a view from behind, N to drop a note, Esc to go back to editing.

The palette button at the right of the status bar, or View > Theme…, picks the colours: light or dark as your system is, or one of 20 themes, the same as in the other Directive Games apps. The arrow keys show each theme as you reach it, Enter keeps it, and Esc goes back.

Blockout looks for a new version when it starts and every few hours. The left of the status bar offers it: Update downloads it, and Restart to update installs it and opens your level again. It asks first if you have unsaved changes. Help > Check for Updates… looks right away.

"Cut plan at" on the toolbar shows only what is below a height in the top view, for levels with more than one floor.

When another program changes the open file (the command line, an AI agent, a text editor), the window reloads it. Ctrl+Z takes the reload back.

## The command line

`blockout-cli` does everything without a window. It is what scripts and AI agents use.

```powershell
cargo run --release -p blockout-cli -- --help
```

| Command | What it does |
| --- | --- |
| `new <file> [--preset fps\|third_person\|platformer]` | start a level |
| `edit <file> [commands.json \| --cmd '<json>'] [--dry-run]` | change it (see `schema` for the commands) and say what the checks think of the change |
| `describe <file>` | the level in words: rooms, doors, what is where |
| `check <file> [--json]` | the problems, numbered, and the route; fails (exit code 1) on errors |
| `render <file> --out a.png [--view plan\|top\|iso\|eye\|eye:<marker>\|camera:<marker>]` | a picture; `plan` needs no graphics card |
| `diff <old> <new> --out d.png` | what changed, drawn on the map |
| `play <file> [--route r.json] [--out trail.png]` | a computer player runs the route with real physics; fails if it does not finish |
| `export <file> --out level.glb` | glTF for game engines |
| `schema` | the file format and the edit commands, as JSON Schema |
| `mcp` | serve all of the above to AI agents (see below) |

## Using it with AI agents

`blockout-cli mcp` is an MCP server: AI coding agents (Claude Code, Codex, Cursor and others) can use it as a set of tools. Point the agent at the built program, for example in Claude Code:

```powershell
claude mcp add blockout -- D:\work\blockout\target\release\blockout-cli.exe mcp
```

The agent can then create a level, edit it, check it, look at it from any angle (it gets the pictures), play it, and see what changed since it started. With the app open on the same file, you watch the agent work and can step in, or undo what it did.

## Download

Builds are not published yet. See [docs/development.md](docs/development.md) to build from source.

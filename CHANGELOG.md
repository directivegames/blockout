# Changelog

Each release's notes come from its section here (`## <version> (<date>)`).
The release workflow fails if the section is missing.

## Unreleased

### New

- A tool shelf that floats over the 3D view, in place of the row of words: every tool is a picture of what it does, with its name and key. View > Show the names of tools makes it smaller.
- Handles to move, rotate and scale the selection, in the 3D view and from above, on the keys other 3D programs use: Q selects, W moves, E rotates, R scales.
- Corners: press Tab on a room, block, ramp, brush or arch to drag its corners, or the round dots in the middle of its sides. Click or draw a box to choose several corners, and press Tab again when done. A block that gets a slanted side becomes a brush. A room keeps its square corners: its walls go along, and its doors stay where they are.
- Join: select rooms that touch and press J, and the wall between them opens from end to end. This makes L, T and U shaped rooms.
- Drag a box to select several pieces, in both views.
- Shift+drag copies pieces. Ctrl+Shift+D makes the next copy just as far on, for rows.
- Snapping: hold V to snap to the corners of other pieces, or X to leave the grid. The grid's step is on the bar under the menu, and on [ and ].
- While you drag, the distance, angle or size shows beside the mouse. Esc puts everything back.
- The commands `rotate`, `scale`, `move_corners` and `join`, for the command line and AI agents.
- `--tool` picks a tool for `blockout --screenshot`.

### Changes

- The tree of floors and pieces is at the right, above the settings of what is selected in it. The views get the room it had.
- R scales. The room tool is now Shift+R.
- In the 3D view, Alt+drag turns the view around the level. A drag from empty space or the floor of a room draws a box to select. Alt with the right button zooms.
- To move a room, select it first, then drag it.

### Fixes

- A door that is selected together with its room no longer slides along the wall when both move, and is not copied twice.

## 0.5.0 (2026-12-22)

Better checks that say why and what to do, soft lamp shadows, and a much easier tool for AI agents.

### New

- The checks warn about places with no way out, such as a pit without stairs, a teleporter into a closed room, or one that comes out in lava.
- Stairs and ramps that run into a ceiling or a floor are named, with the hole that would free them.
- For a place the player cannot reach, the checks say what is in the way: a wall, a height, a gap or a blocked stair. Everything cut off together is one problem, not one each.
- The checks also mention long falls on the way to the goal, storeys that do not quite meet, enemies the player cannot get to, and closed rooms without light in a level with lamps.
- `blockout-cli check` tells which rooms the route goes through, another way to the goal if there is one, and where the largest places are that the player does not reach.
- Ready-made groups for the command line and AI agents: a stairway with its hole and rails, a railing or bars, a torch with its lamp, and a pair of portals (the `build` command). `clear` empties a level, so a whole level can be replaced in one step.
- `blockout-cli render --light` draws a level as play mode shows it, with the light of lamps. `--view "at:x,y,z>x,y,z"` looks from any point toward another, without a marker.
- `blockout-cli play --from` starts at any marker or point. `--to` draws the way of the runs that failed, and a run tells how long the checks expected it to take.
- Changes can be tried without saving them: `describe`, `check`, `render` and `play` take commands to do to a copy first (`--try`, or `try` for AI agents). Agents can also test an idea in a small level that has no file.
- Checkpoints: `blockout-cli checkpoint` and AI agents keep a level under a name, go back to it, and undo the last edits. They lie in a folder `.checkpoints` beside the level.
- A run that gets stuck or loses time says where, for how long and which piece was in its way.
- Commands can place things in a room, counted from the middle of its floor (`in`), and build a room beside another one with a door between them (`adjoin`). An edit by an AI agent can play the new level in the same call.
- `blockout-cli describe --names` and `--near` show single pieces with all their fields. `check` says where the jumps of a route are.
- AI agents get the plan of every floor, or a view into every room, in one call. `--view room:<name>` looks into a room from its best corner. Agents can also send a file of commands, and long answers are shorter.
- `blockout-cli format` explains the level format in words, or only the pieces you name. AI agents get this instead of a long schema.

### Changes

- The shadows of lamps have soft edges, and lit walls and floors throw a little light back into them. They were black blots with ragged edges. Working out the light takes longer in large levels.
- The route goes around a rail or a low wall instead of over it, if there is a way around.
- The checks count every problem, also those that are listed as "more like these". A room that is dark but for one corner is named, too.
- `blockout-cli play --to` lists only the runs to look at one by one, and gives the times of the others.
- A list of edits that fails names every command that is wrong, not only the first.
- A bridge or gallery level with a storey belongs to that storey, in the tree and in its plan. The ceiling of a tall room no longer hides the plan of the storey above. Plans say where teleporters, lifts and jump pads from other storeys come out.

### Fixes

- A hole that starts level with a ceiling goes right through it. Before, an invisible sliver stayed and blocked the way.
- Thin walls are in the way wherever they stand. The checks could see a way through some of them.
- The player no longer hangs in the air beside a railing or a ledge.
- The computer player jumps over danger from low ledges, gets over high railings into a stairwell, and says when it needed more than one try.
- Light close to a lamp fades softly. It was a flat disc with a hard edge.
- Light no longer leaks through a wall into the corner of the room behind it.
- A player who falls onto lava can no longer jump off it unharmed.
- A crate or table under a low ceiling is no trap: the checks know that players step off it.
- An option of `blockout-cli` without its value is an error. It was ignored.
- The edges of things behind a wall no longer show through it.
- A window that looks into a tall room of another storey says so in `describe`. It said "outside".

## 0.4.0 (2026-12-22)

Many new pieces, from arches and lifts to lamps, materials on their surfaces, and levels brought in from Quake III Arena. Large levels are much faster.

### New

- New pieces: free-form solids (Brush), curved sheets (Arch), lifts, jump pads and teleporters. They work in play mode, and the checks count them as ways to get somewhere.
- Water, as a role: the player swims in it.
- Lamps: a new piece that gives light in play mode, with a colour, a brightness and a beam. Walls keep the light out, and rooms without a window are dark until you hang one. Materials can give light too. Levels imported from Quake III Arena bring their lamps and glowing panels, so they look much closer to the game.
- Materials: pictures on the pieces of a level, with gloss, glow and see-through parts. Levels imported from Quake III Arena bring theirs. The Materials button on the toolbar (F4, also while playing) turns them on and off. `blockout-cli render --no-materials` leaves them out.
- File > Import Quake III level… turns levels of Quake III Arena into Blockout levels: `.bsp`, `.map`, or one from a `.pk3`. You need your own copy of the game. `blockout-cli import` and AI agents can convert a whole folder at once.
- Spawn markers, for games where players appear in many places. After you die, play goes on at the next one.
- A new player preset, "Arena shooter", with the size and speed of Quake III Arena's player.
- `blockout-cli play --to all` sends the computer player from the start to each marker, and says which it reached.
- A new app icon: a staircase of blocks with an orange one on top.

### Changes

- Esc no longer ends play mode: it frees the mouse, and Esc again or a click in the view takes it back. Going to another window does the same. Ctrl+P stops playing, as does the Stop playing button that shows while the mouse is free.
- Large levels are much faster to look at and move around in. The view from above is drawn anew only when something in it changes, and the tree draws only the lines on screen.
- The trail of where you walked no longer shows after playing. View > Show play trails brings it back, and Blockout remembers it.
- Blockers no longer show in the realistic light of play mode. View > Hide blockers leaves them out of the views too, and `blockout-cli render --no-blockers` out of the pictures. Levels with more than 20 open with them hidden.
- More than 20 problems of the same kind show as three and a count.
- The checks know more ways: up ramps and steps made of blockers, off a lift at a floor between its ends, and from one jump pad to the next. A pickup in the air counts as reached when the player can jump or fly through it.
- The checks are stricter about jumps, falls and throws: the whole body has to fit through, not only its middle.
- The route goes around danger with room to spare, and jumps over it only when there is no other way.
- The computer player steps off edges, runs up for long jumps, and goes back for another try after it misses one.

### Fixes

- A piece attached to the side of another no longer counts as floating.
- A jump pad throws the player to the top of its arc from anywhere on it.

## 0.3.0 (2026-12-22)

Play mode looks much better: real light and shadows, and a moving body for the player.

- Playing has realistic light: a sun with shadows that are crisp up close and soften away from what casts them, a sky, darker corners, and surfaces that take the light as real ones do. L turns it off and on, and Blockout remembers it.
- The view from behind (V) shows a mannequin as tall as the level's player. It stands, walks, runs, crouches, jumps and lands with you, and sets its feet on the steps it climbs. From the player's own eyes you see its shadow.

## 0.2.0 (2026-12-22)

The first version you can download. Blockout builds game levels from simple shapes, checks them, and lets you play them right away. New since the 0.1.0 prototype:

- Themes: the palette button at the right of the status bar, or View > Theme…, picks one of 20 light and dark themes, or matches the system. They are the same themes as in the other Directive Games apps. The title bar and the views follow.
- Updates: Blockout looks for a new version at start and every 6 hours, and offers it at the left of the status bar, the same way as the other Directive Games apps. Restart to update installs it and opens your level again. Help > Check for Updates… looks right away.
- Closing Blockout with unsaved changes works on Windows: the question about saving them now shows inside the window. It used to open invisibly, and the window stopped answering.
- Moving and resizing pieces is smooth. The checks no longer freeze the window, and they are 10 times faster or more.
- Walking in play mode is smooth: the view no longer moves in small jerks.
- Drag the bar between the 3D view and the plan view to resize them; double-click it to make them even. Blockout remembers it.
- An FPS counter with a graph of recent frames. F3, or View > Show FPS, turns it off and on.
- Build: the checks run when you press the Build button or Ctrl+B, not after every change. Until then a yellow NOT BUILT banner shows over the views, and the old results fade.
- The list of pieces is a tree now: floors, the pieces on each, and the doors and windows of each room, with an icon for each kind of thing. A click goes there, the arrow keys walk it, and a right click duplicates or deletes.
- The menus work from the keyboard: Alt or F10 opens them, Alt+F opens File, and the arrow keys, Enter and Esc do the rest.
- A map in the corner while playing: the floor you are on, where you look, and where the goal is. M hides and shows it.
- Floors: the plan view shows one floor at a time, new pieces go on it, and the floor below shows in outline. Page Up and Page Down change floor. A strip under the plan shows all floors from the side.
- `blockout-cli render --floor <name>`, and the same for AI agents, draws one floor of the plan. `describe` lists the floors, and the commands `add_floor`, `set_floor` and `remove_floor` change them.
- The floor of a room above a room with a ceiling counts as a place to stand. The checks used to see only the ceiling.

## 0.1.0 (2026-12-21)

- The first version of Blockout: a prototype.
- Draw rooms, doors, windows, blocks, ramps, stairs, pillars, holes and markers, from above or in 3D, with undo.
- Checks after every change: where the player can reach, doors and ceilings that are too small, slopes too steep, gaps too wide to jump, floating pieces, and the route from the start to the goal.
- Play the level as the player, with real movement physics, and see your path afterwards.
- `blockout-cli` does it all without a window, and serves it to AI agents over MCP; it can also have a computer player run the level.
- Export to glTF for game engines.

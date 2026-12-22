# Changelog

Each release's notes come from its section here (`## <version> (<date>)`).
The release workflow fails if the section is missing.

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

# Changelog

Each release's notes come from its section here (`## <version> (<date>)`).
The release workflow fails if the section is missing.

## Unreleased

- Themes: the palette button at the right of the status bar, or View > Theme…, picks one of 20 light and dark themes, or matches the system. They are the same themes as in the other Directive Games apps. The title bar and the views follow.
- Updates: Blockout looks for a new version at start and every 6 hours, and offers it at the left of the status bar, the same way as the other Directive Games apps. Restart to update installs it and opens your level again. Help > Check for Updates… looks right away.
- Closing Blockout with unsaved changes works on Windows: the question about saving them now shows inside the window. It used to open invisibly, and the window stopped answering.

## 0.1.0 (2026-12-21)

- The first version of Blockout: a prototype.
- Draw rooms, doors, windows, blocks, ramps, stairs, pillars, holes and markers, from above or in 3D, with undo.
- Checks after every change: where the player can reach, doors and ceilings that are too small, slopes too steep, gaps too wide to jump, floating pieces, and the route from the start to the goal.
- Play the level as the player, with real movement physics, and see your path afterwards.
- `blockout-cli` does it all without a window, and serves it to AI agents over MCP; it can also have a computer player run the level.
- Export to glTF for game engines.

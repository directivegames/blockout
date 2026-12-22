# AGENTS.md

Notes for coding agents working on Blockout. Humans: start with [README.md](README.md) (users) and [docs/development.md](docs/development.md) (developers). The design and the reasons behind it are in [docs/plan.md](docs/plan.md).

Blockout is a level blockout and playtest tool in Rust: an editor window (egui, winit and wgpu), a command line and an MCP server for AI agents, all sharing one core. It ships for Windows (x64) and macOS (Apple silicon only). The main platform for development is Windows.

## Where things are

- `crates/blockout-core`: no UI and no GPU.
  - `level.rs`: the file format (`*.blockout.json`, one piece per line) and the player sizes.
  - `command.rs`: the only way anything changes a level: the app, undo, the command line and the MCP server all go through `apply`. `History` is undo and redo.
  - `checkpoint.rs`: copies of a level file to go back to, and undo for changes from outside the app, in `.checkpoints` beside the file.
  - `join.rs`: opening the wall between rooms that touch.
  - `shape.rs`: the corners and sides of a piece, and moving them.
  - `transform.rs`: turning and scaling pieces, their sizes and corners.
  - `group.rs`: ready-made groups of pieces (stairway, railing, torch, portals, a room beside another), added by the `build` command.
  - `floor.rs`: the floors (storeys) of a level, and which one a piece is on.
  - `geom.rs`: pieces to solid shapes; shared walls; openings and holes cut out. `hull.rs`: free-form solids and curved sheets.
  - `quake.rs`: levels of Quake III Arena turned into ours. `quake/bsp.rs`, `quake/map.rs` and `quake/zip.rs` read the files, and `quake/look.rs` the game's materials.
  - `material.rs`: the materials of a level, which side of a piece has which (`Skin`), and their pictures (`Pictures`), kept in `textures` beside the level file.
  - `light.rs`: the light of lamps and glowing materials, worked out once for a level: soft shadows, and what lit surfaces throw back.
  - `check.rs`: the checks and the reach map (where the player can stand, walk and jump, and the route to the goal). `check/advice.rs`: what the reach map tells beyond that: traps, blocked stairs, why a place is cut off, dark rooms.
  - `format.rs`: the level format in words, made from the types, for agents.
  - `describe.rs`: the level in words. `plan.rs`: the top view as a PNG, drawn on the CPU. `gltf.rs`: the `.glb` export.
- `crates/blockout-render`: draws a level with wgpu, into the window or into an image (`render_image`). `gpu.rs` opens a GPU, falling back to a software one. `shader.wgsl` is the plain look, `pbr.wgsl` the realistic light of play mode. `textures.rs` loads the pictures of materials. `mannequin.rs`: the player's body and its movement, made in code.
- `crates/blockout-sim`: player movement with Rapier (`Sim`), and the headless player that runs a route (`play_route`).
- `crates/blockout-cli`: `blockout-cli`, the command line (`main.rs`, `ops.rs`, `import.rs`) and the MCP server (`mcp.rs`, JSON-RPC over stdin and stdout).
- `crates/blockout`: the app.
  - `editor.rs`: the open level, selection, undo, saving, reloading when the file changes on disk. The checks run only when asked (`build_checks`, the Build button), on their own thread; `checks_old` says the level changed since. `finish_checks` runs them and waits, in tests.
  - `gizmo.rs`: the handles that move, rotate and scale the selection, snapping, and box selection, for both views (`Lens` tells them apart). `shelf.rs`: the tool shelf. `tool_icons.rs`: its pictures.
  - `ui.rs`: the panels and keys. `tree.rs`: the floors and pieces at the right, above the settings. `icons.rs`: their icons. `menu_keys.rs`: the menus by keyboard. `plan_view.rs`: the top view and its tools. `side_view.rs`: the floors from the side. `view3d.rs`: the 3D view's mouse. `play.rs`: play mode. `lamps.rs`: works out the light of its lamps, on its own thread. `minimap.rs`: its map. `perf.rs`: the FPS counter.
  - `frame.rs`: one frame (egui, then the 3D view under it). `app.rs`: the window. `tests.rs`: the app driven by made-up mouse and keys.
- `app-spec.rs`: the app as the updater and the packager know it (`dg-update` and `dg-dist` from [dg-app-kit](https://github.com/directivegames/dg-app-kit)).
- `xtask`: `cargo xtask dist` builds the installer for this platform in `target/dist`.
- `platform/windows`, `platform/macos`: installer script, app bundle, and the `README.txt` that ships with each.
- `examples/demo.blockout.json`: a small level with rooms, doors, stairs, a jump and every marker type.

## Commands

Run all three before saying a change is done; CI fails on any of them:

```powershell
cargo fmt --all
```

```powershell
cargo clippy --workspace --all-targets --locked -- -D warnings
```

```powershell
cargo test --workspace --locked
```

To see the app without a person at the screen, draw it into an image:

```powershell
cargo run -p blockout -- examples/demo.blockout.json --screenshot target/shot.png
```

`--layout split|3d|plan`, `--select <piece>`, `--tool <name>`, `--floor <name>`, `--play`, `--third-person`, `--flat`, `--no-materials` and `--theme <name>` change what it shows. Check UI changes in a light and a dark theme.

## Rules

- **Every change to a level is a `Command`.** Do not change `Level` fields directly from the app or the CLI; add a command if one is missing, so undo, the CLI and the MCP server get it too.
- **The core stays free of UI and GPU.** Anything that can be tested without a window goes in `blockout-core`, with tests.
- **Axes:** metres, Y up, north is -Z, east is +X. Pieces sit on their footprint centre (x, z) and their bottom (y). Yaw is degrees (radians in code) clockwise from north.
- **Errors:** `anyhow` with `.with_context` saying what failed. Show `format!("{err:#}")`.
- **Messages for people and agents** (problems, `describe`, command output) say what is wrong and what would fix it, with numbers and piece names.
- **Release builds use the Windows GUI subsystem:** stdout shows only when redirected or after `attach_console`.
- **Keep the dependency list small.** Shared versions go in `[workspace.dependencies]`.
- **Updates install code from GitHub.** Do not change `app-spec.rs`, the release asset names, the app bundle, or the setup's command line or AppId.

## Tests

- Tests live next to the code in `#[cfg(test)] mod tests`.
- Tests that need a GPU skip themselves when none opens. The app's tests take turns on the GPU (`GPU_TURN`): some drivers crash when devices open at the same time.
- Tests that touch files make a `tempfile` folder.
- Never add levels or other files of Quake III Arena, or levels converted from it. The importer's tests make their own files.
- Name tests as sentences: `dragging_a_piece_moves_it_on_the_grid_as_one_undo_step`.

## Writing style

Code comments, docs, UI text and commit messages use short, plain sentences.

## Keep the docs current

When a change adds or changes a feature, update in the same change: `README.md` if users would notice, `docs/development.md` for build or test changes, and a line under `## Unreleased` in `CHANGELOG.md`.

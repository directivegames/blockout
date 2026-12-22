# Developing blockout

## Layout

- `crates/blockout-core`: the level file, edits and undo, shapes, checks, descriptions, the top-view picture and the glTF export. No UI, no GPU.
- `crates/blockout-render`: draws levels with wgpu, in the window or into an image.
- `crates/blockout-sim`: player movement (Rapier) and the headless player.
- `crates/blockout-cli`: the command line and the MCP server for AI agents.
- `app-spec.rs`: the names the updater and the packager share (`dg-update` and `dg-dist` from [dg-app-kit](https://github.com/directivegames/dg-app-kit)).
- `crates/blockout`: the app (egui, winit and wgpu, as in model-viewer).
- `xtask`: `cargo xtask dist`, the installers (`dg-dist`).
- `platform/windows`, `platform/macos`: installer script, app bundle, and the `README.txt` that ships with each.

## Run

```powershell
cargo run -p blockout -- examples/demo.blockout.json
```

```powershell
cargo run -p blockout-cli -- check examples/demo.blockout.json
```

`blockout --screenshot out.png [level] [--layout split|3d|plan] [--select <piece>] [--tool <name>] [--play] [--third-person] [--flat] [--no-materials] [--theme <name>]` draws the window into an image without opening it, for scripts and agents. The theme is GitHub Light unless `--theme` names another. The 3D views fall back to a software GPU when there is no graphics card. `--third-person` and `--flat` start play mode: from behind the player, and without the realistic light.

To see the mannequin's movement, draw it into one picture, a row for each way to move (add `front` to see it from ahead):

```powershell
cargo run -p blockout-render --example mannequin -- target/mannequin.png
```

Needs a stable Rust toolchain (edition 2024). On Windows, the MSVC build tools; on macOS, the Xcode command line tools.

The colour themes, the button that picks one and the update line come from `dg-ui` in [dg-app-kit](https://github.com/directivegames/dg-app-kit), with its `egui` feature. Its README says how to try a change to the kit here before it is published.

## Test

```powershell
cargo fmt --all
```

```powershell
cargo clippy --workspace --all-targets --locked -- -D warnings
```

```powershell
cargo test --workspace --locked
```

## Environment variables

| Variable | What it does |
| --- | --- |
| `BLOCKOUT_HOME` | Folder for settings instead of the default (`%APPDATA%\blockout`, `~/Library/Application Support/blockout`). Use a temp folder for tests. |
| `BLOCKOUT_CHECK_UPDATES=1` | Makes a build that `cargo xtask dist` did not make look for updates. |
| `BLOCKOUT_FAKE_VERSION=0.0.1` | Pretends to be that version, to test an update against a real release. |
| `BLOCKOUT_DIST` | Set at build time by `cargo xtask dist`; turns on update checks. |
| `BLOCKOUT_SIGN` | Windows packaging: a command that signs one file (`signtool sign …`), run on the exe and on the setup. |

## Packages

`cargo xtask dist` builds the installer for the platform it runs on, in `target/dist/`:

- Windows: `blockout-<version>-windows-x64-setup.exe`. Needs [Inno Setup 6](https://jrsoftware.org/isinfo.php) (`winget install JRSoftware.InnoSetup`); `--no-installer` stops after staging `blockout.exe`.
- macOS: `blockout-<version>-macos-arm64.dmg`, from `platform/macos/bundle.sh`, for Apple silicon only.

The macOS app is signed with the organization's Developer ID, with the hardened runtime, and notarized: `cargo xtask dist` sends the app and then the disk image to Apple's notary service and staples the tickets to both. The release workflow takes the certificate and the notary account from organization secrets: `APPLE_CERTIFICATE` (the `.p12`, base64), `APPLE_CERTIFICATE_PASSWORD`, `APPLE_TEAM_ID`, `APPLE_ID` and `APPLE_APP_SPECIFIC_PASSWORD`. A tag fails without them; other builds are signed ad hoc. To sign a local build the same way, set `SIGN_IDENTITY` to the identity's full name, and the three notary variables to notarize it. The Windows build is not code-signed, so SmartScreen warns on first start; its `README.txt` says how to open it anyway.

### App icon

The icons are `crates/blockout/resources/blockout.ico` (Windows exe and setup) and `blockout.icns` (macOS bundle). From a 1024×1024 `icon.png`, with Python and Pillow:

```powershell
python -c "from PIL import Image; icon = Image.open('icon.png'); icon.save('blockout.ico', sizes=[(n, n) for n in (16, 20, 24, 32, 40, 48, 64, 128, 256)]); icon.save('blockout.icns')"
```

## GitHub Actions

- `ci.yml`, on every pull request and push to `main`: `cargo fmt --check`, then clippy with warnings as errors and the tests, on Windows and macOS.
- `release.yml`, on a `v*` tag (and by hand, or on pull requests that touch packaging): builds both packages and smoke-tests them as a user installs them: `--version`, the app started and still running, a self-update to the latest release, and on Windows the uninstaller. For a tag it then publishes a GitHub release with `SHA256SUMS.txt` and the notes from `CHANGELOG.md`. A tag with a hyphen (`v0.2.0-beta.1`) makes a pre-release. Compiled dependencies come from a cache that runs on `main` save (on a push that changes packaging or `Cargo.lock`, and every Monday so it does not expire); a tag can only read caches made on `main`.

## Releasing

1. Set `version` in `[workspace.package]` of `Cargo.toml`, and run `cargo check` so `Cargo.lock` follows.
2. Turn `## Unreleased` in `CHANGELOG.md` into `## <version> (<date>)`, written for users, from `git log v<previous>..HEAD`. It becomes the release notes; the release fails without it.
3. Commit, push, and wait for CI to pass.
4. Tag and push:

```powershell
git tag v0.1.0
```

```powershell
git push origin v0.1.0
```

To change a published release's notes: `gh release edit v<version> --notes-file <file>`.

## Updates

The status bar offers updates with `dg-ui`'s `egui_update`: it checks at start and every 6 hours, in builds made by `cargo xtask dist`. `blockout --update` does the same from a terminal. It downloads the installer for this platform from the latest GitHub release, checks it against the release's `SHA256SUMS.txt` and installs it. On Windows the setup runs silently in the same mode (just me or all users); on macOS the app bundle is swapped for the one on the disk image. Only installed copies update themselves.

The check calls the GitHub API without a token, so it only finds releases of a **public** repository.

The contract between the updater and the release (change both sides together):

- Release assets are named `blockout-<version>-windows-x64-setup.exe` and `blockout-<version>-macos-arm64.dmg` (from `name` in `app-spec.rs`), with `SHA256SUMS.txt` in `sha256sum` format.
- The setup takes `/SILENT /SUPPRESSMSGBOXES /NORESTART /SP- /CURRENTUSER|/ALLUSERS [/RELAUNCH=yes] [/OPEN=<level>]` and keeps its `AppId`. An installed copy has `unins000.exe` next to it.
- The disk image holds `blockout.app` at its root.

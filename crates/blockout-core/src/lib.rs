//! Blockout's logic and storage. No window, no GPU: everything that can be
//! tested without a screen lives here.
//!
//! - [`level`]: the level file and its pieces.
//! - [`command`]: the one list of edits, and undo.
//! - [`group`]: ready-made groups of pieces, such as a stairway.
//! - [`geom`]: shapes built from pieces.
//! - [`hull`]: free-form solids and curves.
//! - [`material`]: how surfaces look.
//! - [`check`]: reach and the design checks.
//! - [`describe`]: a text summary.
//! - [`plan`]: the top-down plan image, drawn on the CPU.
//! - [`quake`]: levels of Quake III Arena, turned into ours.
//! - [`format`]: the level format in words, for agents.
//! - [`gltf`]: export for game engines and Blender.

pub mod check;
pub mod checkpoint;
pub mod command;
pub mod describe;
pub mod floor;
pub mod format;
pub mod geom;
pub mod gltf;
pub mod group;
pub mod hull;
mod join;
pub mod level;
pub mod light;
pub mod material;
pub mod plan;
pub mod quake;
pub mod settings;
pub mod shape;
pub mod transform;

use std::path::PathBuf;

pub use check::{Problem, Report, Severity, check};
pub use command::{Applied, Command, History, apply, apply_all};
pub use describe::describe;
pub use floor::{Floor, Floors};
pub use geom::{Built, Shape, Solid, build};
pub use level::{Level, Piece, Player, Preset, Role};
pub use material::{Material, Pictures, Skin};

/// The file extension of level files, after `.blockout`.
pub const EXTENSION: &str = "blockout.json";

/// The folder Blockout keeps its files in. `BLOCKOUT_HOME` overrides
/// it, so tests and smoke tests do not touch the user's own files.
pub fn data_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("BLOCKOUT_HOME") {
        return PathBuf::from(home);
    }
    dirs::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("blockout")
}

/// The JSON Schema of the level file and of the commands, for agents and
/// editors.
pub fn schema() -> serde_json::Value {
    serde_json::json!({
        "level": schemars::schema_for!(level::Level),
        "commands": schemars::schema_for!(Vec<command::Command>),
    })
}

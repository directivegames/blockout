//! The headless player.

use anyhow::{Result, bail};
use blockout_core::Level;
use serde_json::Value;

pub fn play(_level: &Level, _route: Option<Vec<[f32; 3]>>, _run: bool) -> Result<Value> {
    bail!("play is not available yet")
}

pub fn trail_png(_level: &Level, _result: &Value) -> Result<Vec<u8>> {
    bail!("play is not available yet")
}

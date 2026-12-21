//! 3D views drawn with the GPU (or a software stand-in).

use anyhow::{Result, bail};
use blockout_core::{Level, Report};

use crate::ops::RenderArgs;

pub fn render(_level: &Level, _report: Option<&Report>, args: &RenderArgs) -> Result<Vec<u8>> {
    bail!("view {:?} is not available yet", args.view)
}

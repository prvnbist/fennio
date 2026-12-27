//! The MCP server behind `fennio mcp`. The two functions and [`ToolInfo`] are
//! fixed; phase D fills them in.

use fennio_core::{Context, Error, Result};
use serde::Serialize;

#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// Offer `run` and `jobs`, which can reach outside the root folders.
    pub allow_run: bool,
}

/// One tool as clients see it. The docs are generated from this.
#[derive(Debug, Clone, Serialize)]
pub struct ToolInfo {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}

/// Serves over standard input and output until the client disconnects. The
/// context must already have its roots set.
pub fn serve(_ctx: Context, _options: Options) -> Result<()> {
    Err(Error::not_built("mcp"))
}

/// Every tool offered with these options.
pub fn tools(_options: Options) -> Vec<ToolInfo> {
    Vec::new()
}

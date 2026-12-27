//! The MCP server behind `fennio mcp`.

mod server;
mod tools;
mod words;

use fennio_core::{Context, Result};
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
pub fn serve(ctx: Context, options: Options) -> Result<()> {
    server::serve(&ctx, options)
}

/// Every tool offered with these options.
pub fn tools(options: Options) -> Vec<ToolInfo> {
    let access = tools::Access {
        read_only: false,
        allow_run: options.allow_run,
    };
    tools::TOOLS
        .iter()
        .filter_map(|tool| {
            let (description, input_schema) = tool.define(access)?;
            Some(ToolInfo {
                name: tool.name.to_owned(),
                description,
                input_schema: input_schema.into(),
            })
        })
        .collect()
}

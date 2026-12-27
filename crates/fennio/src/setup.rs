//! Connects agents to fennio. Phase D builds it.

use fennio_core::{Context, Error, Result};

use crate::cli::SetupArgs;

pub fn run(_ctx: &Context, _args: &SetupArgs, _json: bool) -> Result<i32> {
    Err(Error::not_built("setup"))
}

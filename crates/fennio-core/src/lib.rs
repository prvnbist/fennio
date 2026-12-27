//! Shared behaviour behind `fennio`. The command line and the MCP server are
//! thin layers over this crate, so both behave the same way.
//!
//! Every operation has the shape `fn(&Context, &Request) -> Result<Response>`.
//! Requests and responses live in [`contract`].

pub mod context;
pub mod contract;
pub mod error;
pub mod fsio;
pub mod limits;
pub mod ops;
pub mod protect;
pub mod store;
pub mod syntax;
pub mod timefmt;

pub use context::Context;
pub use error::{Error, ErrorCode, Result};

/// Compact text form of a response, shared by the command line and MCP.
///
/// Do not mention `--offset` here: each front end adds its own "how to get the
/// rest" line from the response's [`contract::Truncation`].
pub trait Render {
    fn render(&self) -> String;

    fn truncation(&self) -> Option<&contract::Truncation> {
        None
    }

    /// True when nothing was found. The command line exits with 1.
    fn is_empty(&self) -> bool {
        false
    }
}

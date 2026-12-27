//! The `fennio` command line. A library as well, so that the docs generator
//! can read the command definitions.

pub mod cli;
mod dispatch;
mod guide;
mod hook;
mod output;
mod setup;

use clap::{Parser, error::ErrorKind};
use fennio_core::Error;

/// Runs the program and returns its exit code.
pub fn main() -> i32 {
    let args: Vec<_> = std::env::args_os().collect();
    match cli::Cli::try_parse_from(&args) {
        Ok(cli) => {
            let json = cli.json;
            dispatch::run(cli, &args).unwrap_or_else(|error| output::error(&error, json))
        }
        Err(e) if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) => {
            output::print(&e.to_string());
            0
        }
        Err(e) => {
            let json = args
                .iter()
                .take_while(|a| *a != "--")
                .any(|a| a == "--json");
            if json {
                let text = e.to_string();
                let message = text.trim().trim_start_matches("error: ");
                output::error(&Error::invalid(message), true);
            } else {
                eprint!("{e}");
            }
            2
        }
    }
}

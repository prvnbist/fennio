//! Project tasks. Phase E builds `docs`, which generates the reference pages
//! from `fennio::cli::Cli`, `fennio_mcp::tools` and `ErrorCode::ALL`.

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("docs") => {
            eprintln!("`docs` is not built yet");
            std::process::exit(3);
        }
        _ => {
            eprintln!("usage: cargo xtask docs [--check]");
            std::process::exit(2);
        }
    }
}

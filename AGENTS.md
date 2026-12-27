# Working on fennio

fennio is one program with file tools for AI agents on macOS.

| Folder | Holds |
|---|---|
| `crates/fennio-core` | All behaviour. Knows nothing about the CLI or MCP |
| `crates/fennio` | The program: options (`cli.rs`), output, guide, setup, hook |
| `crates/fennio-mcp` | The MCP server, shipped inside the program as `fennio mcp` |
| `crates/xtask` | `cargo xtask docs`, which generates the docs reference |
| `apps/website` | Landing page and docs (Astro, Starlight) |

## Commands

```
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo xtask docs                  # regenerate the docs reference (CI checks it)
cargo xtask examples              # print every shell example in the docs
cargo xtask dist                  # build everything a release needs into dist/
vp install && vp run build        # website
```

## How the core fits together

- Every operation is `fn(&Context, &Request) -> Result<Response>` in
  `ops/`. Requests and responses are in `contract.rs`, with an example of each
  in `tests/contract_examples.json`.
- **Paths:** pass every path from a caller through `Context::resolve` (follow
  links, for contents), `resolve_entry` (the entry itself, for moving, removing
  and describing) or `resolve_new` (may not exist yet). They enforce the MCP
  root limits. Check again for paths found while walking if links are followed.
  Use `Context::show` for paths in responses.
- **Changes:** call `Context::ensure_writable` first. Capture the state before
  with `Store::capture`, record it with `begin_change`, make the change, then
  `finish_change`. If it fails, roll back and `abandon_change`.
- **Writes:** only through `fsio::write_atomic`. Read text with
  `fsio::read_text`, adapt a caller's text with `TextFile::adapt`, and write
  with `TextFile::encode`, which keep line endings and the byte order mark.
- **Removing or moving:** call `protect::check_removable` first.
- **Errors:** pick an `ErrorCode`, say what happened, and add a `hint` that
  names the next step.
- **Text output:** implement `Render`. Keep it compact, relative and in a
  stable order. Do not print how to get the next page: each front end adds that
  from `Truncation`. Never go far beyond `limits::MAX_OUTPUT_BYTES`.

## Rules

- Behaviour that a user would notice needs a test. Program-level tests go in
  `crates/fennio/tests/`, using `Sandbox` from `tests/common`.
- Tests never touch the real storage folder, home folder or Trash. `Sandbox`
  redirects them with `FENNIO_DATA_DIR`, `HOME` and `FENNIO_TRASH_DIR`. Never test
  protection by trying to remove a protected folder: test
  `protect::check_removable` instead.
- fennio never prompts, never uses the network and never updates itself.
- On the website and in the README, no claims about speed or cost until
  `bench/` has proved them. Always "fennio, file tools for AI agents".

# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

@AGENTS.md

AGENTS.md above is the source of truth for the layout, the main commands and the
rules. The rest of this file only adds to it.

## More commands

If `cargo` is not found, it is in `~/.cargo/bin`.

```
cargo run -- grep NAME src                             # run the program (the default member is crates/fennio)
cargo test -p fennio --test read_search                # one program-level test file
cargo test -p fennio --test read_search TEST_NAME      # one test in it
cargo test -p fennio-core --lib limits::               # unit tests of one core module
cargo xtask docs --check                               # what CI runs, writes nothing
vp run dev                                             # website dev server
```

`vp run build` also fails on broken internal links.

`cargo run -- …` uses the real history folder and Trash. To try a command that
changes files, set `FENNIO_DATA_DIR` and `FENNIO_TRASH_DIR` to throwaway folders.

## How a call flows

- **Command line:** `cli.rs` (clap types) → `dispatch.rs` (builds the request) →
  `fennio_core::ops` → `output.rs` (`Render` text, or the response as JSON with
  `--json`).
- **MCP:** `server.rs` → the `TOOLS` table in `tools.rs`, which reads the same
  request types straight from JSON → the same `ops`. Several operations share
  one tool and are chosen by `action`. Input schemas come from `contract.rs`, so
  doc comments and field names there are seen by clients.
- **Hints and notes are written for the command line.** `words.rs` in
  `fennio-mcp` rewrites `fennio undo 42` or `--apply` as tool calls. A hint that
  names a new command or option needs an entry there.
- Exit codes: 0 found or done, 1 nothing found (`Render::is_empty`), 2 invalid
  input, 3 any other error. `run` is separate, see `dispatch.rs`.

## Operations that change files

They do not call `Store::capture`, `begin_change` and `finish_change` themselves.
They build a `Plan` (`ops/change.rs`), which does it for them: `Plan::new` checks
that writing is allowed and takes a lock shared by all fennio processes, planned
actions are checked against the disk *as earlier actions would leave it*, and
`Plan::finish` records and carries them out, rolls back on failure, or only
describes them in a preview. `apply` combines several steps in one `Plan`, which
is why operations have a `plan_…` function next to the public one. Use the
`Plan` methods for paths and reads too, not the `Context` or `fs` ones.

`undo` reads the recorded items backwards and depends on their order. Read the
comment at the top of `ops/change.rs` before changing what gets recorded.

Background jobs outlive the caller: `run --bg` starts the program again with the
hidden command `supervise JOB_ID`.

## Adding or changing an operation

These have to agree, and most have a test that fails when they do not:

1. Request and response in `contract.rs`, an example in
   `tests/contract_examples.json`, and the type's name in `tests/contract.rs`.
2. The operation in `ops/`, with `Render` for its response.
3. `cli.rs` and `dispatch.rs`.
4. `tools.rs`, and `COMMANDS` in `words.rs`.
5. `cargo xtask docs`. It generates `commands.md`, `mcp-tools.md` and
   `error-codes.md` in `apps/website/src/content/docs/reference`. Never edit
   those by hand. The other pages there are written by hand.

Shell examples in the README and docs are tested against the real options. Mark
a block `sh` if it can be run as it is, and `text` if not (a placeholder ID, for
example).

## Releases

Pushing a `v*` tag releases. The workflow commits `Formula/fennio.rb` to `main`
itself, so do not edit that file by hand.

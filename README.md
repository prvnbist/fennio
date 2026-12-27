# fennio, file tools for AI agents

One program for macOS that gives an AI agent short search results, safe edits,
undo, folder checkpoints and time-limited commands. It works as a command line
and as an MCP server.

```sh
fennio checkpoint create                              # save the folder
fennio grep getUser src --block                       # see each use inside its function
fennio replace getUser fetchUser src                  # preview, nothing changes
fennio replace getUser fetchUser src --apply          # change every file
fennio run --timeout 120 -- npm test                  # stop after two minutes
fennio undo                                           # put every file back
```

## Install

```text
curl -fsSL https://raw.githubusercontent.com/prvnbist/fennio/main/apps/website/public/install.sh | sh
```

Or with Homebrew:

```text
brew tap prvnbist/fennio https://github.com/prvnbist/fennio
brew install prvnbist/fennio/fennio
```

Then connect your agent with `fennio setup claude`, `codex`, `cursor` or
`claude-desktop`. It shows what it would change, and changes nothing without
`--apply`.

## Know before you rely on it

- `undo` covers changes made with fennio. For anything else, take a checkpoint
  first.
- `fennio rm` uses the Trash and refuses important folders. Plain `rm` is not
  protected.
- `fennio run` is not a sandbox. Commands can reach outside your project.
- The history in `~/Library/Application Support/fennio` can hold sensitive file
  contents. `fennio history clear --yes` empties it.

## Documentation

- [Quick start](https://github.com/prvnbist/fennio/blob/main/apps/website/src/content/docs/start/quick-start.md)
- [Guides](https://github.com/prvnbist/fennio/tree/main/apps/website/src/content/docs/guides)
- [Every command](https://github.com/prvnbist/fennio/blob/main/apps/website/src/content/docs/reference/commands.md)
  and [every MCP tool](https://github.com/prvnbist/fennio/blob/main/apps/website/src/content/docs/reference/mcp-tools.md)

To work on fennio itself, read
[AGENTS.md](https://github.com/prvnbist/fennio/blob/main/AGENTS.md).

Licence: MIT

---
title: Install
description: Four ways to install fennio on a Mac, and how to remove it.
---

fennio is one program for macOS, for Apple silicon and Intel Macs. It holds both
the command line and the MCP server. Pick one way to install it.

## Install script

```text
curl -fsSL https://fennio.dev/install.sh | sh
```

The script downloads the program from GitHub, compares it with the published
checksum and puts it in `~/.local/bin`. It does not use `sudo` and does not
change your shell settings. If `~/.local/bin` is not on your PATH, it prints the
line to add. You can [read the script](/install.sh) first.

The checksum catches a damaged or incomplete download. It comes from the same
place as the program, so it does not prove who made it.

Two settings change what it does:

| Variable | Meaning |
|---|---|
| `FENNIO_INSTALL_DIR` | Where to put the program |
| `FENNIO_VERSION` | A version such as `0.1.0`, instead of the newest |

Give them to `sh`, not to `curl`:

```text
curl -fsSL https://fennio.dev/install.sh | FENNIO_INSTALL_DIR="$HOME/bin" sh
```

## Homebrew

```text
brew tap prvnbist/fennio https://github.com/prvnbist/fennio
brew install prvnbist/fennio/fennio
```

Use the full name in the second line. Homebrew 6 and later asks you to trust
anything outside its own catalogue, and the full name does that for fennio
alone.

## npm

```text
npm install -g fennio
```

Or let an MCP client start it without installing anything first:

```text
npx -y fennio mcp
```

The program comes in a package for your kind of Mac, which npm picks by itself.
There is no install script. If npm is set to skip optional dependencies, the
program is missing and `fennio` says so.

## Cargo

```text
cargo install fennio
```

This builds from source, so it needs [Rust](https://rustup.rs) and Apple's
command line tools.

## Check that it works

```sh
fennio --version
```

An agent can only run `fennio` if it is on the PATH of the shell the agent uses.
If your own shell finds it and the agent does not, restart the agent.

## Update

fennio never updates itself and never uses the network. Update it the way you
installed it: run the script again, `brew upgrade fennio`,
`npm install -g fennio@latest` or `cargo install fennio`.

## Remove

Delete the program the way you installed it: `rm ~/.local/bin/fennio`,
`brew uninstall fennio`, `npm uninstall -g fennio` or `cargo uninstall fennio`.

Your history stays behind in `~/Library/Application Support/fennio`. To delete
it too, run this before you remove the program. Nothing can be undone
afterwards.

```text
fennio history clear --yes
```

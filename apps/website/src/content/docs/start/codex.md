---
title: Codex
description: Connect fennio to Codex.
---

Codex has a shell, so it can run `fennio` like any other command. It only needs
to be told when to use it.

## Set it up

[Install fennio](/start/install/) first. Then look at what would be added:

```sh
fennio setup codex
```

If you are happy with it, let fennio write it:

```sh
fennio setup codex --apply
```

Your existing settings stay as they are, and the old version of any changed file
is kept. Start a new session afterwards.

## The sandbox

Codex can limit which folders a command may write to. fennio keeps its history in
`~/Library/Application Support/fennio`, outside your project. If the sandbox
blocks that folder, changes fail with a `storage` or `permission_denied` error.

Either allow that folder in Codex, or set `FENNIO_DATA_DIR` to a folder that Codex
may write to. It must be a full path, and everything that should share one
history needs the same value.

## Add the MCP server

You do not need it here, because Codex can already run the command line. If you
want the MCP tools as well:

```sh
fennio setup codex --mcp
```

This also only shows the change until you add `--apply`.

## Check that it is used

Ask for something that touches several files, such as renaming a function. Then
run `fennio history` in the project to see what was changed through fennio.

Changes that Codex makes with its own tools are not in fennio's history, and
`fennio undo` cannot revert them.

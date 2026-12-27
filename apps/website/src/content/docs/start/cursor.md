---
title: Cursor
description: Connect fennio to Cursor.
---

Cursor's agent can run `fennio` in its terminal. It only needs to be told when to
use it.

## Set it up

[Install fennio](/start/install/) first. Then look at what would be added:

```sh
fennio setup cursor
```

If you are happy with it, let fennio write it:

```sh
fennio setup cursor --apply
```

Your existing settings stay as they are, and the old version of any changed file
is kept. This connects Cursor in the current folder only, so repeat it in each
project.

## Add the MCP server

You do not need it here, because Cursor can already run the command line. If you
want the MCP tools as well:

```sh
fennio setup cursor --mcp
```

This also only shows the change until you add `--apply`. The server's entry in
`.cursor/mcp.json` holds the full path of fennio on your Mac, so think twice before
committing that file.

## Check that it is used

Ask for something that touches several files, such as renaming a function. Then
run `fennio history` in the project to see what was changed through fennio.

Changes that Cursor makes with its own tools are not in fennio's history, and
`fennio undo` cannot revert them.

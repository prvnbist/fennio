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
is kept.

## Use MCP instead

Add this to `.cursor/mcp.json` in your project, with the project's full path:

```json
{
  "mcpServers": {
    "fennio": {
      "command": "fennio",
      "args": ["mcp", "--root", "/Users/you/project"]
    }
  }
}
```

If Cursor cannot find `fennio`, replace `"fennio"` with the full path that
`which fennio` prints. Apps opened from the Dock may not have the same PATH as
your terminal.

## Check that it is used

Ask for something that touches several files, such as renaming a function. Then
run `fennio history` in the project to see what was changed through fennio.

Changes that Cursor makes with its own tools are not in fennio's history, and
`fennio undo` cannot revert them.

---
title: Claude Desktop
description: Connect fennio to Claude Desktop over MCP.
---

In a normal chat, Claude Desktop has no shell. It starts `fennio mcp` and uses
the tools that this offers.

## Set it up

[Install fennio](/start/install/) first. In a terminal, go to the folder that
Claude Desktop should work in. Then look at what would be added:

```sh
fennio setup claude-desktop
```

If you are happy with it, let fennio write it:

```sh
fennio setup claude-desktop --apply
```

Your existing settings stay as they are, and the old version of the file is kept.
Quit Claude Desktop and open it again afterwards.

## Do it by hand

Open Settings, then Developer, then Edit Config. This opens
`claude_desktop_config.json`. Add fennio with full paths:

```json
{
  "mcpServers": {
    "fennio": {
      "command": "/Users/you/.local/bin/fennio",
      "args": ["mcp", "--root", "/Users/you/Documents/project"]
    }
  }
}
```

`which fennio` prints the path to use for `command`.

## Choose what it can reach

| Option | Effect |
|---|---|
| `--root DIR` | The file tools only work inside this folder. Repeat it for more folders |
| `--read-only` | Refuses every change |
| `--allow-run` | Also offers `run` and `jobs` |

:::caution[Commands can leave the root folders]
`--root` limits the file tools. It does not limit commands. With `--allow-run`, a
command can read and change anything that your user account can. That is why it is
off unless you add it.
:::

Links are followed before the check, so a link inside a root folder does not give
access to what is outside it.

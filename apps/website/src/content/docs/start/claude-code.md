---
title: Claude Code
description: Connect fennio to Claude Code, with an optional hook that blocks plain rm.
---

Claude Code has a shell, so it can run `fennio` like any other command. It only
needs to be told when to use it.

## Set it up

[Install fennio](/start/install/) first. Then look at what would be added:

```sh
fennio setup claude
```

If you are happy with it, let fennio write it:

```sh
fennio setup claude --apply
```

Your existing settings stay as they are, and the old version of any changed file
is kept.

Start a new session afterwards, so that Claude Code reads the instructions.

## Block plain `rm`

```sh
fennio setup claude --hook
```

Without `--apply` this also only shows the change. The hook stops an ordinary
`rm` command before it runs, and tells Claude to use `fennio rm`, which moves
files to the Trash.

:::caution[What the hook does not catch]
It recognises ordinary `rm` commands. It cannot catch every way to delete a file,
such as a script or another program that deletes files itself. Take a
[checkpoint](/guides/undo-and-checkpoints/) before risky work.
:::

## Add the MCP server

You do not need it here, because Claude Code can already run the command line.
If you want the MCP tools as well:

```sh
fennio setup claude --mcp
```

This also only shows the change until you add `--apply`.

## Check that it is used

Ask for something that touches several files, such as renaming a function. Then
run `fennio history` in the project to see what was changed through fennio.

Changes that Claude Code makes with its own editing tools are not in fennio's
history, and `fennio undo` cannot revert them.

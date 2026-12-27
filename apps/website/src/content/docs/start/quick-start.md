---
title: Quick start
description: Search, change and undo in a few commands.
---

These are the commands your agent will use. Trying them yourself is the quickest
way to see what it can do. Run them in a project folder that you don't mind
changing.

## Look around

```sh
fennio tree --depth 2
fennio find '*.ts' src
fennio grep getUser src
```

Results are short by design. When there is more than fits, the last line says so
and gives the command that shows the rest.

## Read only what you need

```sh
fennio outline src/user.ts
fennio view src/user.ts:1-40
fennio view 'src/user.ts#getUser'
```

`outline` lists the functions and types in a file. `view` takes a line range, or
the name of a function or type after `#`.

## Change something

```sh
fennio edit src/user.ts --old 'timeout = 10' --new 'timeout = 30'
```

The old text has to match exactly once. If it matches several times, or not at
all, nothing changes and the error says where the matches are or what is
different.

After a change, fennio prints a short diff and the command that undoes it.

## Change your mind

```sh
fennio history
fennio undo
```

`undo` without a number reverts the newest change in the current folder. It
refuses if the file changed again in the meantime.

## Connect your agent

`fennio setup` shows what to add to your agent's settings. It changes nothing
until you add `--apply`.

- [Claude Code](/start/claude-code/)
- [Codex](/start/codex/)
- [Cursor](/start/cursor/)
- [Claude Desktop](/start/claude-desktop/)
- [Your own agent](/start/your-own-agent/)

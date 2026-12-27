---
title: Undo and checkpoints
description: What undo covers, when to take a checkpoint, and what neither can bring back.
---

There are two ways back, and they cover different things.

| | `undo` | `checkpoint` |
|---|---|---|
| Covers | Changes made with fennio | Everything in a folder, whatever changed it |
| When | Recorded for you | You take one before risky work |
| Goes back | One change at a time | The whole folder, or the files you name |

## Undo a change

```sh
fennio history
fennio undo --dry-run
fennio undo
```

Give a number from `history` to revert a particular change, such as
`fennio undo 42`. An undo is a change too, so you can undo it.

If a file changed after the change you want to revert, `undo` refuses, because it
would lose the newer work. Look at the file first. `--force` does it anyway.

## Take a checkpoint

Edits made by the agent's own tools, by a script or by a build are not in fennio's
history. A checkpoint covers them, as long as you take it first:

```sh
fennio checkpoint create --label 'before upgrade'
fennio checkpoint list
```

See what is different since then, and go back. `restore` shows what would change
until you add `--apply`:

```text
fennio checkpoint diff 7
fennio checkpoint restore 7
fennio checkpoint restore 7 --apply
```

To bring back only some files, name them:

```text
fennio checkpoint restore 7 src/api.ts --apply
```

:::caution
A restore also removes files that are new since the checkpoint. fennio takes
another checkpoint just before restoring and prints its number, so you can return
to where you were.
:::

A checkpoint leaves out:

- `.git`. Your commits and branches are not touched by a restore either.
- Files that `.gitignore` excludes, such as `node_modules`. Add `--all` to
  include them.

On a normal Mac disk, a checkpoint shares unchanged data with your files instead
of copying it. On a disk that cannot do that, it makes a full copy.

## Delete safely

```sh
fennio rm --dry-run build
```

`fennio rm` moves files to the Trash. It refuses:

- your home folder and the standard folders in it, such as `Documents`
- system folders and whole disks
- `.git` and everything inside it
- the folder you are in, and any folder above it
- more than 100 files and folders at once, unless you raise `--max-items`

:::caution[This protects `fennio rm` only]
Plain `rm`, a script or another program does not go through these checks, and what
it deletes is not in the Trash. For Claude Code there is a
[hook](/start/claude-code/#block-plain-rm) that stops ordinary `rm` commands. For
everything else, take a checkpoint first.
:::

## What cannot be brought back

- **Old changes.** History is kept for 30 days or up to 1 GB, whichever comes
  first.
- **Very large files.** Files over 50 MB are not saved when they change. fennio
  says so when it happens.
- **Anything outside files**, such as a database, a sent request or a published
  package.

fennio is a safety net while you work, not a backup. Keep using Git and Time
Machine.

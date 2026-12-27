---
title: Storage and privacy
description: What fennio keeps on your Mac, for how long, and how to delete it.
---

fennio never uses the network. It has no account, no analytics and no update
check. What it keeps stays on your Mac. Commands that you start with
`fennio run` can use the network as usual.

## What it keeps

Everything is in one folder:

```text
~/Library/Application Support/fennio/
```

| Name | Holds |
|---|---|
| `index.db` | The list of changes, checkpoints and jobs, with paths and commands |
| `blobs/` | The contents of files before and after each change |
| `checkpoints/` | The files in each checkpoint |
| `logs/` | The full output of commands started with `fennio run` |

:::caution[This can include secrets]
If a file with a password or key is changed with fennio, a copy of it is in the
history. The same goes for files in a checkpoint and for anything a command prints.
The folder is only readable by your user account, but it is not encrypted by
fennio, and your backups may include it.
:::

## How long it is kept

Items are deleted after 30 days, or earlier when everything together is larger
than 1 GB. The oldest go first. Nothing from the last hour is deleted. This
happens while you use fennio, so if you stop using it, the folder stays as it is.

Files over 50 MB are not saved when they change, and `undo` cannot bring them
back.

## Delete it now

```text
fennio history clear --yes
```

This deletes the history, the checkpoints and the logs of finished jobs. Nothing
can be undone afterwards. Files that `fennio rm` moved to the Trash stay there
until you empty it.

## Use another folder

Set `FENNIO_DATA_DIR` to a full path. Changes recorded in one folder cannot be
undone from another.

## This website

These pages load nothing from other sites and set no cookies. There are no
trackers. Your choice of light or dark is kept in your own browser.

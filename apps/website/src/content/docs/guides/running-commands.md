---
title: Running commands
description: Run commands with a time limit, short output and a full log.
---

```sh
fennio run --timeout 120 -- npm test
```

`run` shows how the command ended, the first and last lines of its output, and
where the full log is. The command goes after `--`.

It stops after 120 seconds unless you set another `--timeout`. macOS has no
`timeout` command, so this also works where a script expects one. Processes that
the command started are stopped too.

## Exit codes

`run` ends with the command's own exit code, so it fits into scripts. If the time
runs out, the exit code is 124.

## Use shell features

The command is started directly, not through a shell. Pipes, `&&` and `*` do not
work by themselves. Start a shell when you need them:

```sh
fennio run -- sh -c 'npm run lint && npm test'
```

## Look at more of the output

The whole output is kept. Read it with `jobs logs` and the job's number:

```text
fennio jobs logs 3 --grep 'error|warn'
fennio jobs logs 3 --offset 200 --limit 100
```

To see more lines straight away, use `--head` and `--tail`.

## Keep something running

`--bg` returns at once and leaves the command running, for example for a
development server:

```text
fennio run --bg -- npm run dev
fennio jobs wait 4 --for 'listening on'
fennio jobs stop 4
```

`jobs wait` returns when a line matches, or when the job ends. `jobs list` shows
what is still running. A background job has no time limit unless you set one.

## Take a checkpoint first

`--checkpoint` takes a [checkpoint](/guides/undo-and-checkpoints/) of the folder
before the command starts:

```sh
fennio run --checkpoint -- npm run format
```

## What `run` does not protect

`run` is not a sandbox. The command has the same access as you do. It can change
files outside the project and use the network. The `--root` option of
[`fennio mcp`](/reference/commands/#fennio-mcp) does not hold it back either.
That is why the MCP server only offers `run` with `--allow-run`.

The log holds everything the command printed, including passwords or keys if it
printed any. See [storage and privacy](/reference/storage-and-privacy/).

---
title: Your own agent
description: Use fennio from an agent you build, on the command line or over MCP.
---

There are two ways in. Both give the same results, because both use the same code.

## Run the command line

Use this when your agent can start programs. Add `--json` to get results that are
easy to parse:

```sh
fennio --json grep getUser src
```

- Results go to standard output. Errors go to standard error.
- The [exit code](/reference/exit-codes/) says how it went.
- Errors have a stable [code](/reference/error-codes/) and usually a hint about
  what to do next. Pass the hint on to the model.
- fennio never asks a question, so it never waits for an answer.
- When a result is cut short, it has a `truncation` field. Pass its
  `next_offset` as `--offset` to continue.

`fennio guide` prints short instructions that you can put in your system prompt:

```sh
fennio guide
```

## Several changes at once

`fennio apply` reads a plan as JSON. Either every step works, or nothing changes:

```sh
fennio apply --dry-run <<'EOF'
{
  "steps": [
    { "op": "edit", "path": "src/user.ts", "edits": [{ "old": "getUser", "new": "fetchUser" }] },
    { "op": "mkdir", "path": "src/users" },
    { "op": "move", "from": "src/user.ts", "to": "src/users/fetch.ts" }
  ]
}
EOF
```

[Safe multi-file changes](/guides/multi-file-changes/) describes the steps.

## Connect over MCP

Use this when your agent already speaks MCP. Start this program and talk to it over
standard input and output:

```text
fennio mcp --root /path/to/project
```

The [MCP tools](/reference/mcp-tools/) page lists what it offers. Add
`--read-only` to refuse every change. `run` and `jobs` are only offered with
`--allow-run`, because commands can reach outside the root folders.

## Keep test runs apart

fennio keeps its history in your Library folder. Set `FENNIO_DATA_DIR` to the full
path of another folder to keep a test run away from your real history.

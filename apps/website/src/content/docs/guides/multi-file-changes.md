---
title: Safe multi-file changes
description: Rename or change something in many files, with a preview and a way back.
---

## The same change everywhere

To rename `getUser` to `fetchUser`, start with a safety net and a look at each
use:

```sh
fennio checkpoint create --label 'before rename'
fennio grep getUser src --block
```

`--block` shows the whole function around each match, so you can tell which ones
should change.

Now preview it. `replace` changes nothing until you add `--apply`:

```sh
fennio replace getUser fetchUser src
fennio replace getUser fetchUser src --apply
```

Then run your tests with a time limit:

```sh
fennio run --timeout 120 -- npm test
```

If they fail and you want to go back, use the undo command that `replace --apply`
printed. Without a number, `undo` reverts the newest change in this folder:

```sh
fennio undo
```

### Match only what you mean

`replace` works on plain text, so `getUser` also matches inside `getUserName`.
Use a regular expression with word boundaries to avoid that:

```sh
fennio replace --regex '\bgetUser\b' fetchUser src
```

Limit it to some files with `--glob`, and leave some out with `!`:

```sh
fennio replace getUser fetchUser src --glob '*.ts' --glob '!*.test.ts'
```

Files that `.gitignore` excludes are left alone unless you add `--no-ignore`.

## Different changes that belong together

Use `apply` when each file needs something else. It reads a JSON plan from a file
or from standard input:

```sh
fennio apply <<'EOF'
{
  "steps": [
    { "op": "edit", "path": "src/api.ts", "edits": [{ "old": "v1", "new": "v2", "all": true }] },
    { "op": "write", "path": "src/version.ts", "content": "export const version = 2;\n" },
    { "op": "remove", "path": "src/legacy.ts" }
  ]
}
EOF
```

If any step fails, everything is put back and no file is different. The whole plan
is one change in the history, so one `undo` reverts all of it.

| Step | Fields |
|---|---|
| `edit` | `path`, `edits`, and optionally `expect_hash` |
| `write` | `path`, `content`, and optionally `overwrite`, `parents` |
| `mkdir` | `path`, and optionally `parents` |
| `copy` | `from`, `to`, and optionally `overwrite` |
| `move` | `from`, `to`, and optionally `overwrite` |
| `remove` | `path`. It goes to the Trash |

Add `--dry-run` to see the result without making it.

## When a file may have changed

If something else could be editing the same files, pass the hash that `view` or
`info` showed. The edit is refused if the file is different now:

```text
fennio edit src/api.ts --expect-hash 9f2c4a1b0d3e5f67 --old v1 --new v2
```

## Mistakes in the result

After a change, fennio checks the syntax of Rust, Go, Python, JavaScript,
TypeScript and Swift files. If the change introduced an error, it warns you. It
does not block the change, because a file is often broken halfway through a series
of edits.

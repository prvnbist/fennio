---
title: Searching well
description: Find files and text, and read only the part you need.
---

## Find files

```sh
fennio find '*.rs'
fennio find 'src/**/*.test.ts'
fennio find --ext ts,tsx --newer 2h
fennio find --type dir --depth 2
```

A pattern without a slash is compared with the name only. Put patterns in quotes,
so that your shell does not expand them first.

`--sort modified` puts the newest first, and `--sort size` the largest.

## Search inside files

```sh
fennio grep 'fetch\w+' src
fennio grep -F 'user[0]' src
fennio grep -i todo --glob '*.md'
```

The pattern is a regular expression. `-F` takes it as plain text, which saves you
from escaping brackets and dots.

Start wide and then narrow it down:

```sh
fennio grep getUser --mode files
fennio grep getUser src/api --block
```

| Option | Shows |
|---|---|
| `--mode files` | Only the names of files that match |
| `--mode count` | How many matches each file has |
| `-C 3` | Three lines around each match |
| `--block` | The whole function or type around each match |

`--block` works in Rust, Go, Python, JavaScript, TypeScript and Swift.

## Nothing found

The exit code is 1 when nothing matches. That is not an error.

fennio skips hidden files and files that `.gitignore` excludes. If an empty result
may be because of that, it says so. Add `--no-ignore` or `--hidden` to include
them:

```sh
fennio grep DEBUG --no-ignore --hidden
```

## Read what you found

```sh
fennio view src/api.ts:40-90
fennio view 'src/api.ts#Client.send'
fennio view src/api.ts:1-20 src/user.ts:30-60
fennio view src/api.ts --around 120
```

Name a method with its type, as in `Client.send`. When a file is too long to show
in full, you get its outline and its first lines, so you can pick the next range.

`outline` gives only the list of functions and types:

```sh
fennio outline src/api.ts src/user.ts
```

## Results that are cut short

Every result has a limit. When one is cut short, the last line gives the exact
command that continues. `--limit` and `--offset` let you choose the part
yourself.

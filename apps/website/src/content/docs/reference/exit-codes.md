---
title: Exit codes
description: What the exit code of a fennio command means.
---

| Exit code | Meaning |
|---|---|
| 0 | It worked |
| 1 | It worked, and there was nothing to show, such as a search without matches |
| 2 | The command was used in the wrong way |
| 3 | It failed. The error says why, and usually what to do next |

## Commands that differ

| Command | Exit code |
|---|---|
| `fennio run` | The exit code of the command it ran |
| `fennio run`, time ran out | 124 |
| `fennio run`, command ended by a signal | 128 plus the number of the signal |
| `fennio run --bg` | 0 once the command has started |
| `fennio jobs wait`, time ran out | 124 |

`fennio run` can therefore also end with 1, 2 or 3 because the command did. With
`--json`, look at `job.exit_code` in the result, or at `error`, to tell the two
apart.

Every error also has a [code](/reference/error-codes/) that says what went wrong.

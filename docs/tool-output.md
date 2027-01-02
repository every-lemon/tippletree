# Tool output compression

Large tool results waste context and push a session toward compaction. The
agent loop keeps every tool result that exceeds a character budget out of the
model's context, while the full text stays on disk and is addressable from the
`tool_output` tool.

## How it works

After a tool runs (and after any diagnostics, lint, snapshot, or checkpoint
notes are appended to its result), the loop measures the result. Results at or
below `max_chars` reach the model unchanged. A result over the budget is written
to `<state dir>/tool-output/<id>.txt` and the model receives a compressed
version instead:

```
<first 80 lines>

[... 4987 of 5200 lines (194311 chars) omitted ...]
<last 40 lines>

[tool output compressed: 201240 chars, 5200 lines; full text saved as out-19a1b2c3-0. Use tool_output {"id":"out-19a1b2c3-0","action":"grep","pattern":"<pattern>"} to search it or tool_output {"id":"out-19a1b2c3-0","action":"read","offset":<line>,"limit":<count>} to read specific lines.]
```

The head keeps roughly 60% of the character budget and the tail the other 40%,
each also bounded by the configured line counts, so a single enormous line
(minified JSON, a long diff) is cut on a character boundary rather than
swallowed whole.

The same compressed text is what the transcript shows and what is persisted in
the session; `post_tool_use` hooks still receive the full result as
`tool_result`. The stored copy is the only place the full text lives, so it
survives compaction.

## `tool_output` tool

The built-in `tool_output` tool (default permission `allow`) reads the stored
copies:

| Argument | Meaning |
| --- | --- |
| `action` | `read` (default), `grep`, or `list` |
| `id` | stored output id from the compression note |
| `offset` | 1-based first line for `read` (default 1) |
| `limit` | number of lines for `read` (default 200) |
| `pattern` | regular expression for `grep` |
| `max_matches` | maximum lines `grep` returns (default 50) |

```json
{"id": "out-19a1b2c3-0", "action": "read", "offset": 400, "limit": 50}
{"id": "out-19a1b2c3-0", "action": "grep", "pattern": "error\\[|failed"}
{"action": "list"}
```

`read` returns numbered lines and reports which slice of the file it covered,
so the model can page forward with another `offset`. `grep` returns matching
line numbers and stops at `max_matches`, reporting how many matches exist in
total. Each response is itself capped at 20,000 characters.

## Configuration

`[tools.tool_output]` controls compression:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `compress` | bool | `true` | compress oversized tool results before they reach the model |
| `max_chars` | integer | `20000` | character budget for a tool result; larger results are stored and compressed |
| `head_lines` | integer | `80` | leading lines kept in the compressed result |
| `tail_lines` | integer | `40` | trailing lines kept in the compressed result |

```toml
[tools.tool_output]
compress = true
max_chars = 12000
head_lines = 40
tail_lines = 20
```

## Notes

- Individual tools already truncate their own output (for example `shell` and
  `read` cap at 100,000 characters). Tool output compression sits after those
  caps and catches everything that still reaches the loop oversized: MCP
  results, custom tools, diagnostics appended to edits, and combined outputs.
- `read` also clips each line at 2,000 characters on a character boundary and
  marks it `… [line truncated: <n> chars]`, so a single minified line cannot
  fill the whole result.
- Set `compress = false` to return results verbatim; the `tool_output` tool
  then only lists and reads whatever earlier runs stored.
- Stored outputs are plain text files under the state directory; deleting the
  `tool-output` folder is safe and only makes old ids unreadable.
- The spool is bounded: every save prunes the oldest files first until the
  folder holds at most 200 files and 50 MB, and it never deletes the file it
  just wrote. A pruned id stops resolving in `tool_output`, so a compression
  note from an old session can point at an id that is no longer on disk.

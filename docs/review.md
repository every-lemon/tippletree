# Review mode

Review mode pauses file-changing tool calls (`write` and `edit`) so each diff
hunk can be approved, rejected, or edited before anything is written.

Enable it in `config.toml`:

```toml
[review]
enabled = true
auto_approve = false
context_lines = 2
```

With `enabled = true` and `auto_approve = false`, both the TUI and
`tipple chat` route file changes through a review gate:

- **TUI**: a review overlay shows one hunk at a time. `↑`/`↓` select a hunk,
  `a` approves it, `r` rejects it, `e` edits its replacement lines, `A`/`R`
  approve or reject all hunks, and `Enter` applies the selected decisions.
  `Esc` rejects the whole change.
- **`tipple chat`**: for each hunk, answer `a` (approve), `r` (reject), or
  `e` (edit; enter replacement lines ending with a single `.`). The new file
  content is assembled from the accepted and edited hunks.

`auto_approve = true` skips the review prompt while leaving review enabled in
configuration. `tipple run` is non-interactive and does not use the review
gate.

The tool result reported back to the model records how many hunks were
applied, and a rejected change is returned as a tool error without touching
the file.

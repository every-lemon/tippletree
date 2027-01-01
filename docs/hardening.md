# Core hardening

The core crates avoid panics on untrusted or malformed input. Run the static check after core changes:

```sh
python3 scripts/check-core-panics.py
```

The check reads the crate list from the root `Cargo.toml` workspace members, so a new crate is scanned as soon as it joins the workspace. Within a file, only a `mod tests` item behind `#[cfg(test)]` ends the production scan; a test-only helper or a literal mentioning `#[cfg(test)]` mid-file no longer hides the code below it.

## Flake hunt

Timing-sensitive integration tests repeat in a separate CI workflow so intermittent failures surface before they reach main:

- `.github/workflows/flake.yml` reruns the CLI library tests and the pty, platform, surface-extras, experience, serve, and approvals suites five times every six hours, and on manual dispatch with a `rounds` input.
- `scripts/flake-hunt.sh [rounds] -- <command>` repeats any test command locally and exits non-zero on the first failing round.

## Soak

Long-session resource growth is checked by a scheduled workflow:

- `.github/workflows/soak.yml` builds the CLI and runs `scripts/soak.py` daily and on manual dispatch with a `turns` input (default 300), uploading the JSON report.
- `scripts/soak.py --binary target/debug/tipple` drives `tipple run` against an in-process stub Anthropic provider for 300 turns with 100 KB `read` results and repeated compactions, sampling `/proc/<pid>/status` for RSS, file descriptors, and threads. It fails on a non-zero exit, a process that stalls after its last event, missing turns or compactions, peak RSS above 128 MB, more than 64 file descriptors or 32 threads, any file left in the child's `TMPDIR`, or a run over 120 seconds.

## Input limits

- The web dashboard server reads request lines and headers through the bounded line reader, closing the connection as soon as a line passes 16 KiB instead of buffering to the next newline, and rejects bodies over 32 MiB.
- The app-server accepts NDJSON lines and Content-Length frames up to 64 KiB per header line and 16 MiB per frame. Oversized input returns an `InvalidData` I/O error instead of allocating an unbounded buffer.
- Updater and marketplace `.tar.gz` and updater `.zip` extraction rejects any archive whose inflated entries exceed 256 MiB (per entry for the updater binary, total for marketplace plugins) before unpacking them.
- The debug adapter (DAP) client reads header lines through the bounded line reader and rejects a `Content-Length` over 16 MiB, matching the LSP client, instead of allocating a buffer of any declared size.
- The provider event-stream decoder rejects frame declarations larger than 16 MiB, clears malformed buffers, and caps partial buffer accumulation.
- The SSE parser caps a partial unterminated line buffer at 16 MiB and accumulated event data at 8 MiB, dropping oversized malformed events and recovering on the next frame.
- The MCP stdio client reads server output through a bounded line reader capped at 16 MiB per line; an oversized line closes the connection instead of growing an unbounded buffer.
- The browser DevTools websocket client caps a single frame and the reassembled message across continuation frames at 64 MiB, bounds the TCP connect and the upgrade handshake at five seconds each, and runs each DevTools call against the tool timeout (`timeout_ms`, default 15 s, max 120 s) so an unresponsive page cannot hang a tool call.
- Update downloads stream in chunks, stop with an error past 128 MiB, and carry a 120 second request timeout instead of buffering the whole asset with no limit.
- Tool output, file reads, image reads, update downloads, and provider response decoding keep their existing explicit input and output caps.
- Every tool call is validated against the tool's own JSON schema before permissions are checked or the tool runs: missing required arguments, arguments of the wrong type, values outside a declared `enum`, unknown arguments (unless the schema allows extra properties), strings over 1 MiB, and nesting past 24 levels are rejected with an `invalid arguments for <tool>: ...` error that names the offending argument.

## Reviewed panic-capable sites

The core check allows the following justified residuals:

- Mutex and RwLock lock acquisition unwraps. These panic only if another thread already panicked while holding the same in-process lock, which is a poisoned-lock invariant rather than malformed-input behavior.
- Static regular expressions in web search parsing. The regex literals are fixed at compile time and cannot fail to compile.
- HMAC construction in SigV4 signing. HMAC accepts keys of any length, so the call cannot fail.
- Test modules and integration test fixtures are excluded from the production scan.

Application code uses checked slicing or capped buffers for external protocol data, git porcelain output, front matter values, update arguments, and patch parsing. Snippet extraction clamps character ranges after case folding.

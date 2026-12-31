# Architecture

Tippletree is organized as a small dependency stack with a strict direction:
lower layers never depend on higher ones.

```
tt-core  <-  tt-protocol  <-  tt-cli / tt-tui / tt-update
```

## Layers

### tt-core

The foundation. It owns everything that is independent of how a person
talks to the agent:

- **Provider layer** — model/provider clients, streaming responses, tool-call
  encoding, and retry/error classification.
- **Agent loop** — the turn loop that drives the model, dispatches tool
  calls, and decides when a turn is finished.
- **Tools** — the tool registry and built-in tools.
- **Session store** — persistence of conversation history and run state.
- **Config** — loading and merging user, project, and environment settings.

`tt-core` has no dependency on any other workspace crate.

### tt-protocol

The contract between the core engine and every frontend. It depends on
`tt-core` (for shared types and version information) and defines the message
types, events, and version handshake used across that boundary. Frontends
speak `tt-protocol`; they do not reach past it into core internals.

### tt-cli, tt-tui, tt-update

The three consumers, each depending on `tt-core` and `tt-protocol` and on
nothing else in the workspace:

- **tt-cli** — the `tt` binary: non-interactive and scripted use.
- **tt-tui** — the interactive terminal interface.
- **tt-update** — checks for and applies new binary releases.

They are siblings; none depends on another.

## Port order

Upstream behavior is ported in the order established by the architecture
survey:

1. **OpenCode** — provider layer and agent loop foundation.
2. **Codex** — tool execution and sandboxing behavior.
3. **OpenClaw** — gateway/protocol and multi-provider concerns.
4. **jcode** — terminal UI and session ergonomics.

Each upstream is vendored read-only under `source/` and mapped to a single
owning layer above; the survey (`TIPP-2`) remains the authoritative source
for the detailed per-module mapping.

## Reference sources

| Folder | Upstream | License |
| --- | --- | --- |
| `source/opencode` | anomalyco/opencode | MIT |
| `source/codex` | openai/codex | Apache-2.0 (with NOTICE) |
| `source/openclaw` | openclaw/openclaw | MIT |
| `source/jcode` | 1jehuang/jcode | MIT |

These trees are reference only: they are excluded from the Cargo workspace
and are never edited in place. See [`THIRD-PARTY-NOTICES.md`](../THIRD-PARTY-NOTICES.md).

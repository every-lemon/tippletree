# Port Map

TippleTree keeps every upstream reference tree under `source/` as a read-only
vendored snapshot. Modules that we intend to adapt are re-homed under
`source/<part>/<source>/<part-code>/`, one folder per owning part. Each moved
folder remains under its upstream license (`source/<source>/LICENSE`), and the
summaries in `THIRD-PARTY-NOTICES.md` continue to apply.

Anything not yet classified stays under its original `source/<source>/` path.
The adapted Rust for each part lives in `part/<part>/`, replacing the earlier
`crates/tt-*` stubs.

## Crate layout

| Part | Crate | Role |
| --- | --- | --- |
| `part/core` | `tipple-core` | Version, shared foundations, and the protocol handshake types folded in from the old `tt-protocol` crate |
| `part/config` | `tipple-config` | Loading and merging user, project, and environment settings |
| `part/provider` | `tipple-provider` | Model/provider clients, streaming, tool-call encoding, retries |
| `part/loop` | `tipple-loop` | Turn loop, tool dispatch, completion decisions |
| `part/tools` | `tipple-tools` | Tool registry and built-in tools |
| `part/session` | `tipple-session` | Conversation history and run-state persistence |
| `part/term` | `tipple-term` | Terminal buffers, diff rendering, layout, styles, input, and widgets |
| `part/tui` | `tipple-tui` | Interactive terminal interface composed from `tipple-term` widgets and layout |
| `part/cli` | `tipple-cli` | The `tipple` binary and scripted use |
| `part/updater` | `tipple-updater` | Release checks and self-update |
| `part/sandbox` | `tipple-sandbox` | Execution sandboxing |

## Part mapping

### core

- Source: none. This is TippleTree's own foundation.
- Adapt: version reporting plus the protocol handshake previously in
  `crates/tt-protocol` (now `tipple_core::protocol`).
- Drop: nothing.

### config

- Source: `source/config/jcode/jcode-config-types` (upstream: 1jehuang/jcode,
  MIT).
- Adapt: typed settings model, lenient deserialization, update policy,
  keybindings and display defaults as the config schema.
- Drop: desktop/menubar-only presentation, power-management fields, and
  jcode-specific session settings.

### provider

- Sources:
  - `source/provider/opencode/ai-rs` (upstream: anomalyco/opencode, MIT),
    with crates `opencode-ai`, `opencode-ai-bench`, `opencode-ai-replay`.
  - `source/provider/jcode/jcode-provider-*` (upstream: 1jehuang/jcode, MIT),
    19 crates covering core, Anthropic, OpenAI, OpenRouter, Gemini, Bedrock,
    Copilot, Antigravity, metadata, env, doctor, and the runtime crates.
- Adapt: provider trait, request/response models, streaming events, tool-call
  encoding, error classification and retries; per-provider request shaping
  from the jcode provider crates.
- Drop: the bench and replay harnesses, timestamped regression fixtures, and
  jcode-only UI/telemetry hooks.

### loop

- Sources:
  - `source/loop/codex/core` (upstream: openai/codex, Apache-2.0 + NOTICE),
    the `codex-rs/core` crate.
  - `source/loop/openclaw/agent-core` (upstream: openclaw/openclaw, MIT),
    `packages/agent-core`.
- Adapt: the agent turn loop, turn state, compaction, steering and
  interruption semantics, tool dispatch, and completion detection.
- Drop: codex cloud/backend integrations, auth flows, code-mode hosting,
  telemetry, and the openclaw test suites and harness fixtures.

### tools

- Sources:
  - `source/tools/codex/tools` (upstream: openai/codex, Apache-2.0 + NOTICE),
    the `codex-rs/tools` crate.
  - `source/tools/codex/apply-patch` (the `codex-rs/apply-patch` crate).
  - `source/tools/codex/execpolicy` (the `codex-rs/execpolicy` crate).
- Adapt: tool registry entries, JSON-schema tool definitions, request/response
  schemas, the patch parser and applier, and the execpolicy rule parser and
  checker.
- Drop: MCP/plugin install hooks, UI-only message catalogs, code-mode
  bindings, and sandbox migration helpers.

### session

- Source: `source/session/codex/rollout` (upstream: openai/codex,
  Apache-2.0 + NOTICE), the `codex-rs/rollout` crate.
- Adapt: session/rollout record format, recorder, listing, search, and
  session indexing.
- Drop: SQLite state database metrics, remote/cloud storage paths, and
  experimental image-field migrations.

### term

- Source: TippleTree's own terminal layer, with rendering concepts adapted from
  the terminal UI references listed under `tui`.
- Adapt: terminal enter/restore, cell buffers with wide-character support,
  diff-based rendering, layout, styles, input parsing, and reusable widgets.
- Owns: terminal screen output, rendering lifecycle, and the widget/layout
  surface used by every `tipple-tui` screen.

### tui

- Sources:
  - `source/tui/jcode/` (upstream: 1jehuang/jcode, MIT): `jcode-tui` and the
    `jcode-tui-*` crates (core, render, messages, style, markdown, mermaid,
    permissions, tool display, usage overlay, session/account pickers, anim,
    visual debug, workspace).
  - `source/tui/codex/tui` (upstream: openai/codex, Apache-2.0 + NOTICE), the
    `codex-rs/tui` crate.
- Adapt: terminal rendering, message and tool display, markdown/mermaid
  rendering, permission prompts, session picker, and selection ergonomics.
- Drop: provider account pickers, voice/analytics panels, visual-debug
  overlays, codex app-server session glue, and backend banners.

### cli

- Source: none re-homed. The CLI is written for TippleTree and consumes the
  parts above; it produces the `tipple` binary.
- Adapt: nothing upstream.
- Drop: nothing.

### updater

- Source: `source/updater/jcode/jcode-update-core` (upstream: 1jehuang/jcode,
  MIT).
- Adapt: release channel selection, version comparison, and update
  resolution.
- Drop: jcode-specific packaging and release endpoints.

### sandbox

- Sources:
  - `source/sandbox/codex/linux-sandbox` (upstream: openai/codex,
    Apache-2.0 + NOTICE), the `codex-rs/linux-sandbox` crate: Landlock,
    seccomp, bwrap launcher, mounts and credential filtering.
  - `source/sandbox/codex/bwrap` (the `codex-rs/bwrap` crate): the bundled
    bwrap entry point.
- Adapt: Linux sandbox policy application, filesystem/network restriction
  setup, and the bwrap launcher contract.
- Drop: WSLg specifics, managed TCP/DNS relay, proxy lifecycle helpers, and
  Windows sandbox code (which stays unclassified under `source/codex/`).

## Unclassified reference trees

Left in place under `source/<source>/` for future classification:

- `source/opencode` — everything except `packages/ai-rs` (for example
  `packages/core`, `packages/ai`, `packages/cli`, `packages/tui`,
  `packages/protocol`, `packages/schema`).
- `source/codex` — everything except the moved crates under
  `source/codex/codex-rs/` (for example `cli`, `exec`, `config`, `protocol`,
  `app-server*`, `sandboxing`, `windows-sandbox-rs`, `model-provider*`,
  `shell-command`, `file-system`).
- `source/openclaw` — everything except `packages/agent-core` (for example
  `packages/gateway-protocol`, `packages/llm-core`,
  `packages/model-catalog-core`, `packages/net-policy`, `packages/retry`,
  `packages/tool-call-repair`, `packages/terminal-core`).
- `source/jcode` — everything except the `jcode-config-types`,
  `jcode-provider-*`, `jcode-tui*`, and `jcode-update-core` crates (for
  example `jcode-core`, `jcode-storage`, `jcode-tool-core`, `jcode-sdk`,
  `src`).

## Open questions

- The old `tt-protocol` crate has no dedicated part in the current layout; its
  handshake types now live in `tipple_core::protocol` and can be promoted to
  their own part if the boundary grows.

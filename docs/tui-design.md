# TippleTree TUI Design

Status: implemented design brief for the interactive surface of the single
Rust binary. Scope: `part/tui` (crate `tipple-tui`, brand TippleTree) and its
rendering layer `part/term` (crate `tipple-term`). The TUI composes screens
from `tipple-term` buffers, layout splits, styles, and widgets; `crossterm`
remains only the input event backend. The build-order checklist at the end is
retained as the historical implementation order.

This document is grounded in the three vendored upstream terminal UIs:
`source/jcode/crates/jcode-tui*` (layout, animation scheduling, keybind
normalisation, message caches), `source/opencode/packages/tui` (the
OpenCode-class pane model, leader-key keymap, overlays and sidebar), and
`source/codex/codex-rs/tui` (ratatui/crossterm event loop, composer, shimmer,
side-pane divider dragging, snapshot-stable rendering). Those upstream trees
are references only; TippleTree does not depend on ratatui. The goal is to
reach OpenCode-class power from the first usable release rather than growing
it in a later rewrite.

---

## 1. Layout

TippleTree always runs in the terminal's alternate screen with mouse capture
and bracketed paste enabled. The screen is a vertical stack of three bands,
with the middle band split horizontally when the side panel is open:

```
┌ TippleTree ─ session: fix-stream-cursor ─ 2 tabs ─────────────────────────┐
│                                                                          │
│  Transcript stream (virtualized, sticky-tail)          │ Side panel      │
│  ─ user message                                        │ [Files|Diff|Todo]│
│  ─ assistant thinking / text (streaming)               │  src/tui/...    │
│  ─ tool card (collapsed by default, expandable)        │  src/core/...   │
│  ─ diff block (inline preview, full view in panel)     │                 │
│                                                         │                 │
├────────────────────────────╫───────────────────────────┤ (drag divider)  │
│ Input bar: / command palette · @ file mention           │                 │
│ > _                                                     │                 │
├─────────────────────────────────────────────────────────┴────────────────┤
│ ● streaming  model: claude-sonnet   ~/proj  main  12.4k tok  $0.03  ? help│
└──────────────────────────────────────────────────────────────────────────┘
```

### Panes

| Pane | Location | Purpose | Sizing |
| --- | --- | --- | --- |
| Tab bar | Top, row 0 | Session title, open session tabs, update badge | 1 row, fixed |
| Transcript stream | Left/main column, flexible height | Scrollback of user messages, reasoning, assistant markdown, tool cards, inline diffs, approval prompts | Flex (fills remaining width/height) |
| Composer (input bar) | Below transcript, above status | Multiline prompt editor, slash-command and `@`-mention completion, model pill | 1–8 rows, auto-grows, drag-resizable |
| Side panel | Right column, toggled | Files tree, working Diff viewer, Todo list, Usage/cost | Default 38 cols, clamped 24–50% of width, drag-resizable, hidden under 100 cols |
| Status bar | Bottom, last row | Run state + spinner, active model, cwd, git branch, token/cost counters, key hint | 1 row, fixed |
| Overlays | Centered modal | Model switcher, command palette, session list, help, theme picker, approval/question dialogs | 60–80% of screen, capped 80×24 |

### Responsive rules

- Width ≥ 100 cols: side panel visible by default; divider at 38 cols from
  the right (clamped to 24–50% of width).
- 60 ≤ width < 100: side panel starts hidden; `leader b` opens it as a
  full-height overlay instead of a split.
- Width < 60 or height < 12: refuse to start interactively and print a
  plain message with the minimum size, matching the codex behaviour rather
  than rendering a garbled screen.
- The transcript is a virtualized buffer: only the visible window plus a
  small overscan is formatted per frame. Message parts are cached by
  content hash so a streaming delta re-renders only the tail block
  (the approach used by `jcode-tui-messages` cache and
  `jcode-tui-render/layout.rs`).
- When the user is scrolled up (not following the tail), new stream output
  never moves the viewport; a "jump to latest (n new lines)" pill appears
  in the transcript's bottom-right corner and `G` or clicking it re-attaches
  the tail. This is the sticky-tail state from
  `jcode-tui-core/src/anchor_stability.rs`.

---

## 2. Input model

Focus is a single `PaneId` (`Composer`, `Transcript`, `SidePanel`,
`Overlay(kind)`). Key events are routed first to the focused overlay if one
is open, then to the focused pane, then to global bindings. A leader key
(`Ctrl+X`, following OpenCode) prefixes pane and session management so that
ordinary typing in the composer never collides with commands; the leader
timeout is 2 s (configurable) and a small `⌘`-style hint appears in the tab
bar while it is armed.

Key matching normalises modifiers and handles the macOS Option-character
translation table exactly as `jcode-tui-core/src/keybind.rs` does, so
bindings are declared once as `(KeyCode, KeyModifiers)` pairs and matched
platform-independently.

### Keybinding table

| Context | Keys | Action |
| --- | --- | --- |
| Global | `Ctrl+C` (empty composer) / `Ctrl+D` / `<leader> q` | Exit TippleTree |
| Global | `Ctrl+P` | Command palette |
| Global | `?` (outside composer) | Help overlay listing all bindings |
| Global | `<leader> b` | Toggle side panel |
| Global | `<leader> 1` / `<leader> 2` / `<leader> 3` | Focus transcript / composer / side panel |
| Global | `Tab` / `Shift+Tab` (outside composer) | Cycle pane focus |
| Global | `<leader> n` / `<leader> l` | New session / session list |
| Global | `<leader> w` | Close current tab |
| Global | `Ctrl+Tab` / `Alt+Down`, `Ctrl+Shift+Tab` / `Alt+Up` | Next / previous session tab |
| Global | `<leader> s` | Status dialog (version, protocol, providers) |
| Global | `<leader> z` | Toggle mouse capture (release for native terminal selection) |
| Composer | `Enter` | Send prompt |
| Composer | `Shift+Enter` / `Alt+Enter` | Insert newline |
| Composer | `/` at empty line | Open slash-command palette (`/model`, `/new`, `/compact`, `/clear`, `/help`, `/diff`, `/git`, `/todo`, `/theme`) |
| Composer | `@` | File mention completion rooted at cwd |
| Composer | `Tab` / `Shift+Tab` | Complete next / previous suggestion; accept inline file path |
| Composer | `Up` / `Down` (empty line or history mode) | Walk prompt history |
| Composer | `Ctrl+R` | History reverse search |
| Composer | `Ctrl+E` | Open `$EDITOR` for the current draft |
| Composer | `Esc` | Close palette or, when idle, interrupt the running turn |
| Composer | `Ctrl+U` | Clear current line |
| Transcript | `j`/`k`, `Up`/`Down` | Scroll one line |
| Transcript | `PgUp`/`PgDn` or `Ctrl+B`/`Ctrl+F` | Scroll page |
| Transcript | `Ctrl+U` / `Ctrl+D` | Half-page scroll |
| Transcript | `g` / `G` | Jump to top / re-attach tail |
| Transcript | `Enter` on a tool card | Expand/collapse tool card |
| Transcript | `y` | Copy selected block (OSC 52 with native fallback) |
| Transcript | `<leader> f` | Find in transcript |
| Side panel | `1`–`4` | Switch Files / Diff / Todo / Usage tab; `/git` opens the Git tab with an action |
| Side panel | `j`/`k`, `Enter` | Navigate tree / open file in `$EDITOR` (read-only preview inline otherwise) |
| Side panel | `]` / `[` | Next / previous diff hunk |
| Side panel | `n` / `p` | Next / previous diff file |
| Side panel | `v` | Toggle unified / split diff |
| Side panel | `m` | Mark file reviewed |
| Side panel | `d` | Toggle diff source (working tree / last turn) |
| Model switcher | `Ctrl+M` or `/model` | Open switcher; type to filter, `Enter` apply, `Ctrl+F` favourite, `Esc` cancel |
| Approval dialog | `y` / `n` / `a` / `1`–`9` | Approve / deny / approve always / pick numbered choice |
| Question dialog | `1`–`9`, `Enter` | Answer free-form or select from provided options |

### Mouse behaviour

Mouse events are enabled with `EnableMouseCapture` and interpreted against
hit-test rectangles computed by the same layout pass that draws the frame
(so hit-tests can never drift from the render).

| Gesture | Target | Behaviour |
| --- | --- | --- |
| Click | Any pane | Focus that pane; click in transcript selects a block; click on a tab switches tab |
| Click | Side panel divider or composer top border | Select the split for resizing; cursor becomes horizontal/vertical resize hint |
| Drag | Divider or composer top border | Resize in real time, clamped to the pane's min/max; a `DividerDrag` state is held from `Down` through `Drag` to `Up` (as in codex `side_pane.rs`) |
| Scroll wheel | Focused pane, or the pane under the cursor | Transcript and side panel scroll 3 lines per notch (`LINE_SCROLL_AMOUNT`); over the composer it walks input history |
| Click | Tool card header | Toggle expanded/collapsed |
| Click | Overlay backdrop | Dismiss cancelable overlays only (model switcher, palette); never dismiss approval dialogs |
| Shift+drag / `<leader> z` | Anywhere | Bypass mouse capture for native terminal selection and copy |

Mouse handling is routed through the same `PaneId` focus model, so every
drag-resize result persists in the user's config as the pane's size in
columns/rows.

---

## 3. Animation layer

All animation is a pure function of an injected monotonic clock and is
drawn only when the event loop requests a frame. Nothing calls `sleep` in a
render path.

### Frame scheduler

The event loop is a single `select` over four sources: crossterm terminal
events (key, mouse, paste, resize), protocol events from core, a tokio
interval tick, and a "dirty" flag raised by state reductions.

- A frame is requested immediately when state is dirty (keystroke, protocol
  delta).
- While an animation is live, the tick interval drops to the animation's
  frame budget: 16 ms (60 fps) for overlay fade/slide and streaming cursor
  pulse, 33 ms (30 fps) for shimmer, 80 ms for the spinner (the braille
  frame cadence from OpenCode `spinner-frames.ts`).
- When nothing is animating the tick falls back to an idle heartbeat of
  250 ms for status counters and git-branch refresh (matching jcode's
  `REDRAW_IDLE`), and to a 5 s deep-idle tick when the window is unfocused.
- Frame generation is skipped entirely when the computed frame buffer is
  byte-identical to the last one, so an idle terminal issues zero writes.

### What animates

| Animation | Trigger | Period / cadence | Implementation |
| --- | --- | --- | --- |
| Streaming cursor | Assistant text is mid-stream | 500 ms blink, solid while streaming into the tail | A single-cell reverse-video block appended to the last live text span |
| Spinner | Turn in progress (`TurnStarted` until `TurnCompleted`) | 80 ms per frame across 10 braille frames (`⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏`) | Status bar and inline tool card activity indicator share one frame index derived from elapsed time |
| Token shimmer | Thinking / reasoning block while streaming | 2 s sweep, 5-cell half-band on each side | Codex-style span blending from base foreground to highlight with bold fallback for non-truecolor terminals (`shimmer.rs`) |
| Fade / slide | Overlays open or close (model switcher, palette, diff viewer) | 150 ms ease-out, `smootherstep` ease | Overlay opacity and 4-cell upward slide offset, clamped to finish exactly at `t = duration` |
| Fade-in on new blocks | New assistant message or tool card arrives | 200 ms | Span mask sweep from left to right, skipped for already-rendered history on resume |
| Pane focus pulse | Focus changes between panes | 180 ms one-shot | Border colour interpolates from accent to rest colour |
| Attention dot | Approval or question pending while unfocused | 1 s soft pulse | Tab-bar dot opacity |

Reduced motion: config `[ui] animations = "off" | "full"` (default
`full`). `off` freezes every time-dependent style to `t = 0` so golden
render tests and screen readers see a stable frame; `full` is the default.
Per-terminal capability detection (truecolor vs 256 vs 16 colours) degrades
the shimmer to `DIM`/`BOLD` level styling as codex does.

---

## 4. State and event model

The TUI state machine talks directly to the core loop and session store in
process through `part/cli`; the headless JSON-RPC frontend lives separately in
`part/server` and is documented in [`server-protocol.md`](server-protocol.md).
The TUI reducer is `TuiState` with `Event`/`AppEvent` inputs and `Effect`
outputs in `part/tui/src/state.rs`.

### Headless protocol reference (implemented in `part/server`, versioned from v1)

Requests (client → server):

- `Hello { protocol_version, core_version }` handshake at startup; mismatch
  refuses startup with a readable error.
- `CreateSession { cwd, model }` / `LoadSession { id }` / `ListSessions` /
  `RenameSession` / `DeleteSession`.
- `SubmitPrompt { session_id, parts: Vec<InputPart>, model: Option<ModelId>, mode: Mode }`
  where `InputPart` covers text, file mentions, pasted blocks, and images.
- `Interrupt { session_id }`.
- `SetModel { session_id, model }`.
- `Compact { session_id }`, `SetMode { session_id, mode }`.
- `ResolveApproval { call_id, decision }`, `AnswerQuestion { question_id, answer }`.
- `SetProviderConfig` for `/model` configuration changes.

Events (server → client), all carrying `session_id` and a monotonic `seq`:

- `SessionStarted { session_id, model, cwd }`, `SessionSnapshot { session }`
  (a complete state snapshot used after resume or reconnect, so the reducer
  never has to replay full history).
- `TurnStarted`, `TurnCompleted { usage }`.
- `MessageStarted { message_id, role }`.
- `PartDelta { message_id, part_id, kind: Text | Reasoning, delta }` — the
  hot streaming path; deltas are coalesced per frame by the TUI.
- `PartCompleted { message_id, part_id }`.
- `ToolCallStarted { call_id, name, input }`,
  `ToolCallProgress { call_id, output_delta }`,
  `ToolCallCompleted { call_id, status, output, duration_ms }`.
- `DiffUpdated { files }`, `TodoUpdated { items }` — drive the side panel.
- `ApprovalRequested { call_id, summary, choices }`,
  `QuestionAsked { question_id, prompt, options }`.
- `ModelChanged { model }`, `SessionTitleChanged { title }`.
- `UsageUpdated { input_tokens, output_tokens, cost_usd }`.
- `Error { class, message, retryable }`.

All protocol types are `Serialize + Deserialize` (serde) even though the
first transport is an in-process channel, so the transport can be swapped
later without touching the TUI.

### Reducer and handles

The TUI is a pure state machine:

- `TuiState` holds the session view models (ordered messages, per-part
  render cache, scroll anchors, side-panel data, focus, pane sizes, modal
  stack).
- `TuiState::apply(event: CoreEvent) -> Vec<Effect>` updates state and
  returns effects. Effects are either `Send(CoreRequest)` (to core), or
  UI-local: `RequestFrame`, `CopyToClipboard(text)`, `PlayBell`,
  `OpenEditor(path)`.
- Input handling calls `TuiState::handle_key(KeyEvent)` / `handle_mouse(...)`,
  which use the same `Effect` return type.
- The runner owns `mpsc::Sender<CoreRequest>` and `mpsc::Receiver<CoreEvent>`
  plus a `CoreClient` trait; tests substitute an in-memory mock core that
  scripts events, so every rendering and interaction test is deterministic.

Streaming deltas are consumed as they arrive but the transcript render
cache invalidates only the tail `PartId`, keeping per-frame work O(visible
lines) rather than O(session length).

---

## 5. Build order

Each phase leaves the binary building and tested; phases are independent
commits on the surface lane.

- [ ] **T0 — Terminal lifecycle.** Raw mode, alternate screen, mouse
      capture, bracketed paste, panic hook that restores the terminal, and
      clean shutdown on exit. Unit test the guard with a mock writer.
- [ ] **T1 — Frame loop and layout skeleton.** Event loop `select` over
      input/protocol/tick, frame scheduler with dirty flag, idle heartbeat,
      and the pane tree (tab bar, transcript, composer, status bar) with
      responsive rules and minimum-size refusal.
- [ ] **T2 — Protocol client seam.** Add the request/event enums and
      `Hello` handshake in `part/server`; define the client seam in
      `part/tui`; implement an in-memory mock core for tests.
- [ ] **T3 — Transcript rendering.** Virtualized scrollback, markdown
      rendering (streaming-safe), tool cards, inline diffs, sticky-tail
      anchor, scroll keys, copy.
- [ ] **T4 — Composer and slash commands.** Multiline editor, `Enter` /
      `Shift+Enter`, history, `/` command palette, `@` file mentions, draft
      persistence, external editor.
- [ ] **T5 — Live core wiring.** `part/cli` wires real core to the TUI via
      the protocol; streaming deltas, interrupt (`Esc`), error banners,
      token usage in the status bar.
- [ ] **T6 — Side panel.** Files tree, Diff viewer (unified/split, hunk
      navigation, reviewed marks), Todo list, Usage tab; tab bar.
- [ ] **T7 — Overlays.** Model switcher with filter and favourites, session
      list and tabs, help, status dialog, approval and question dialogs with
      keyboard selection.
- [ ] **T8 — Mouse.** Click-to-focus, divider drag-resize with persisted
      sizes, wheel scrolling, overlay backdrop dismissal, mouse-capture
      toggle for native selection.
- [ ] **T9 — Animation layer.** Clock-driven cursor, spinner, shimmer,
      overlay fade/slide, focus pulse, reduced-motion setting, snapshot
      freeze mode for tests.
- [ ] **T10 — Session ergonomics.** Create/switch/close tabs, resume with
      `SessionSnapshot`, compact, rename, theme switching, update-available
      badge from `part/updater`.
- [ ] **T11 — Hardening.** Golden render tests at multiple terminal sizes
      and colour depths, keymap coverage tests, a throughput test that
      coalesces a 10k-delta stream without dropping frames, and a fuzz test
      for malformed mouse/key events.

### Reference map

| Concern | Upstream reference |
| --- | --- |
| Keybinding normalisation, platform Option handling | `source/jcode/crates/jcode-tui-core/src/keybind.rs` |
| Layout metrics, pane rect hit-testing | `source/jcode/crates/jcode-tui-render/src/layout.rs`, `source/codex/codex-rs/tui/src/app/side_pane.rs` |
| Redraw cadence and idle tiers | `source/jcode/crates/jcode-tui/src/tui/redraw_schedule.rs` |
| Message streaming cache and anchors | `source/jcode/crates/jcode-tui-core/src/stream_buffer.rs`, `jcode-tui-messages` |
| Leader keymap and pane commands | `source/opencode/packages/tui/src/config/keybind.ts` |
| Spinner frames and fade-in sweeps | `source/opencode/packages/tui/src/component/spinner-frames.ts`, `fade-in-text.tsx` |
| Shimmer and color fallbacks | `source/codex/codex-rs/tui/src/shimmer.rs` |
| Mouse drag semantics | `source/codex/codex-rs/tui/src/app/side_pane.rs`, `conversation_workspace.rs` |


## Motion and brand palette

The default `tippletree` theme uses the brand palette: Canopy Green
`#1F7A4C` for accent and focus, Deep Canopy `#14523B` for structural chrome,
Ink `#0D1F1A` background, and Snow `#EAF4EE` foreground. Success, warning,
error, selection, diff, and status-colour tokens stay in the green family.

Motion is clock-driven and rendered through the `tipple-term` diff renderer:
the opening splash lights the bulb-tree rows from bottom to top, streaming
and thinking states pulse the status bulb and shimmer the active label, tool
calls spin, overlays fade/slide, and a short "done" flourish marks a finished
turn. `[tui] animations = "off"`, `/animations`, or reduced-motion prefs
freeze all motion; non-TTY sessions and `TERM=dumb` disable animation
automatically. Idle frames render statically with no continuous redraw cost.

## OpenCode-style interaction map

- **Chat view**: sticky bottom composer; transcript blocks for user,
  assistant, tool, reasoning, and subagent output; click or `t` expands a
  tool card with args and output; streaming shows a caret; a vertical
  scrollbar tracks the visible window; `G` jumps to the newest output; copy
  is available via `Ctrl+Shift+Y`, `/copy`, and visual mode.
- **Prompt composer**: multiline editing with `Shift+Enter`, Up/Down history,
  `/` fuzzy command palette with descriptions, `@` file autocomplete, image
  paste with chips, and a persistent hint row above the status bar.
- **Dialogs and palette**: centered bordered dialogs over a dimmed backdrop
  with content-sized height; `Ctrl+P` command palette with fuzzy filtering,
  descriptions, shortcut hints, recent choices; model/agent/session/theme
  pickers; permission and review prompts; slash palette and @ file popup
  ellipsize long rows instead of clipping mid-word.
- **Sidebar and sessions**: collapsible right panel with an overlay mode
  below 100 columns, a persistent agent/model/MCP context header, Files,
  Diff, Todo, Usage, Git, and Sessions tabs, deduplicated touched-file
  entries, and timestamped session titles with message counts and models.
  Tab labels size to the available bar width; the status bar uses compact
  priority segments at narrow widths so agent, permission, session, cwd, and
  branch stay visible.
- **Leader keys and toasts**: `Ctrl+X` (configurable as `leader`) opens a
  one-key leader layer: `p` command palette, `m` model picker, `n` new tab,
  `s` session picker, `a` cycle agent, `b` toggle sidebar, `t` theme, and
  `?` help. Existing direct bindings continue to work. Ephemeral feedback
  appears as a top-right toast and clears automatically.

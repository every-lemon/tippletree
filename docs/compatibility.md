# Compatibility matrix

What Tipple is built and checked against: operating systems and
architectures, terminals and terminal capabilities, providers, and model
families. Each row says whether CI verifies it automatically or whether it is
a manual check.

`scripts/test-compatibility.py` keeps this page honest against the tree: the
OS table must match the release archives in `.github/workflows/release.yml`,
the cross-compile targets must match `.github/workflows/ci.yml`, the provider
table must match `KNOWN_PROVIDERS` in `part/provider/src/registry.rs`, and the
image protocol names must match `ImageProtocol` in
`part/term/src/graphics.rs`.

## Operating systems and architectures

Every release target is built from the same workspace and carries the same
archive layout (`tipple` or `tipple.exe`, licence/README/CHANGELOG, `docs/`,
`man/`, `completions/`).

| Target | Archive | Automated check |
| --- | --- | --- |
| Linux x86_64 (glibc) | `tipple-linux-x86_64.tar.gz` | full workspace test, clippy, fmt on `ubuntu-latest`; release build |
| Linux aarch64 (glibc) | `tipple-linux-aarch64.tar.gz` | `cargo check --workspace` nightly on `ubuntu-24.04-arm`; release build |
| Linux x86_64 (musl, static) | `tipple-linux-x86_64-musl.tar.gz` | `cargo check --workspace` nightly on `ubuntu-latest`; release build checked to be statically linked |
| macOS (Intel and Apple silicon, universal) | `tipple-macos-universal.tar.gz` | `cargo check --workspace` on every push to main for aarch64 and nightly for both arches on `macos-latest`; release build lipos the two arches and checks both are present |
| Windows x86_64 (MSVC) | `tipple-windows-x86_64.zip` | `cargo check --workspace` on every push to main and nightly on `windows-latest`; release build |
| Windows aarch64 (MSVC) | `tipple-windows-aarch64.zip` | `cargo check --workspace` nightly on `windows-latest`; release build on `windows-11-arm` |

Linux `.deb` and `.rpm` packages (nfpm) and a Windows installer (Inno Setup)
are produced by the release workflow and checked there: the deb is installed
and run, the rpm's metadata and file list are inspected, and the installer is
run silently before the installed `tipple.exe --version` is checked.

Not covered automatically yet: a real end-to-end run on Windows or macOS
(`tipple run`, TUI), the `tipple update` path on Windows (it replaces a
running executable, so it cannot rename over itself; tracked separately);
the musl archive is built and checked for static linking but not exercised on
an Alpine host.

## Terminals

The TUI emits ANSI/VT sequences: alternate screen, cursor hide/show, SGR mouse
tracking (mode 1006), and bracketed paste.

| Terminal capability | Behaviour | Automated check |
| --- | --- | --- |
| Raw input mode | `termios` raw mode on unix; `GetConsoleMode`/`SetConsoleMode` with `ENABLE_VIRTUAL_TERMINAL_INPUT` on Windows | `tipple-term` unit tests for the escape sequences; the Windows console path compiles in the cross check but is not exercised in CI |
| Terminal size | `ioctl(TIOCGWINSZ)` on unix; `GetConsoleScreenBufferInfo` on Windows | same as above; falls back to 80x24 when the query fails |
| Inline images | `kitty`, `sixel`, or `off`, detected from the environment | `tipple-term` unit tests drive `ImageProtocol::detect_with` |
| Images: override | `TIPPLETREE_IMAGE_PROTOCOL` or `TIPPLE_TREE_IMAGE_PROTOCOL` = `kitty`, `sixel`, `off` | unit tested |
| Images: detection | `KITTY_WINDOW_ID`, `WEZTERM_EXECUTABLE`, `TERM` containing `kitty`, `ghostty`, `foot`, `sixel`, `mlterm`, `yaft`; `TERM_PROGRAM` = `ghostty`, `wezterm`, `foot` | unit tested |
| Mouse and paste | SGR mouse and bracketed paste are enabled on enter and restored on leave | sequence unit tests; no automated check for a real terminal |

Terminals that only understand plain ANSI (no truecolor, no mouse) still get
the TUI; colour falls back to the nearest supported shade and mouse reporting
is ignored by the terminal.

## Providers

`tipple models` lists the live catalog; the table below is the set of
provider names the binary knows (`KNOWN_PROVIDERS`).

| Provider | Notes | Automated check |
| --- | --- | --- |
| `anthropic` | Anthropic API | provider registry and catalog unit tests |
| `openai` | OpenAI API | provider registry and catalog unit tests |
| `openrouter` | OpenAI-compatible gateway | registry unit tests |
| `groq` | Groq API | registry unit tests |
| `deepseek` | DeepSeek API | registry unit tests |
| `xai` | xAI API | registry unit tests |
| `mistral` | Mistral API | registry unit tests |
| `together` | Together API | registry unit tests |
| `gemini` | Google Gemini API | provider registry and catalog unit tests |
| `azure` | Azure OpenAI | registry unit tests |
| `ollama` | local, default `http://localhost:11434` | registry unit tests |
| `llamacpp` | local llama.cpp server | registry unit tests |
| `bedrock` | AWS Bedrock (SigV4) | registry unit tests |
| `copilot` | GitHub Copilot | registry unit tests |
| `vertex` | Google Vertex AI | registry unit tests |

Live API calls are not made in CI: every provider is exercised against local
fixtures or stub transports in unit tests, not against the real service.

## Model families

Curated defaults per provider live in `part/provider/src/catalog.rs`
(`curated_models_for`); `tipple models` prints the resolved catalog, including
context window, output limit, and price.

| Provider | Curated models (default catalog) |
| --- | --- |
| `anthropic` | `claude-opus-4-1`, `claude-sonnet-4-5`, `claude-haiku-4-5`, `claude-3-5-haiku-latest` |
| `openai` | `gpt-5`, `gpt-5-mini`, `gpt-4.1`, `gpt-4.1-mini`, `o4-mini` |
| `gemini` | `gemini-2.5-pro`, `gemini-2.5-flash` |
| `groq` | Llama and Mixtral models served by Groq |
| `deepseek` | `deepseek-chat`, `deepseek-reasoner` |
| `xai` | `grok-4`, `grok-3` |
| `mistral` | `mistral-large-latest`, `codestral-latest` |
| `together` | together-hosted open models |
| `openrouter` | openrouter-hosted models |
| `azure` | `gpt-4o`, `gpt-4o-mini`, `gpt-4.1`, `gpt-5` |
| `bedrock` | `amazon.nova-pro-v1:0` |
| `copilot` | `gpt-4o`, `claude-3.5-sonnet`, `o3-mini` |
| `vertex` | `gemini-2.5-pro`, `gemini-2.5-flash`, `gemini-2.0-flash`, `gemini-1.5-pro`, `gemini-1.5-flash` |

Model *versions* move faster than releases: the catalog is a default list, not
a promise that a provider keeps serving a given snapshot. New versions can be
selected by model id without a code change, and the offline demo provider
(`--demo`) covers the agent loop without any model call.

## What runs where

| Area | Automated | Manual before a release |
| --- | --- | --- |
| Workspace tests (Linux x86_64) | every pull request | — |
| Cross-compile (Windows, macOS aarch64 per pull request; plus aarch64 Linux and macOS x86_64 nightly) | yes | — |
| Release archives, checksums, and signatures | release workflow | check the assets, `SHA256SUMS`, and `SHA256SUMS.sigstore` after publishing (`docs/release.md`) |
| Installer script (`scripts/install.sh`) | fixture tests in the required job | one real install per platform from the published release |
| Updater | unit tests over an in-memory filesystem | `tipple update --check` after a release |
| Terminal raw mode and real terminals | unit tests only | smoke the TUI in a real terminal on each OS |
| Provider APIs | unit tests against stubs | a live call per provider with a key |

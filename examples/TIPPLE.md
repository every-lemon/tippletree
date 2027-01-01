# Project instructions

## Overview

Acme Web keeps the Rust API (`crates/api`) and the TypeScript dashboard
(`web/`) in one workspace. Keep changes scoped to the package you were asked
to touch and leave unrelated code alone.

## Commands

- Build API: `cargo build --workspace`
- Test API: `cargo test --workspace`
- Lint API: `cargo clippy --workspace --all-targets`
- Format API: `cargo fmt --all`
- Install dashboard dependencies: `pnpm --dir web install --frozen-lockfile`
- Test dashboard: `pnpm --dir web test`
- Typecheck dashboard: `pnpm --dir web typecheck`

The same commands are packaged as environment recipes in
`.tippletree/env.md`; run one with `tipple env run test` or
`tipple env run lint`.

## Conventions

- Rust: rustfmt formatting, `thiserror` for error types, no `unwrap()` or
  `expect()` on request input in handlers.
- TypeScript: strict mode, named exports only, no default exports.
- Keep pull requests small and focused: one behavior change per pull request.
- Never commit secrets. Configuration comes from environment variables and
  is documented in the README.

## Commit style

commit subject: Added for <3-5 word thing>

## Review expectations

Check the review checklist in `.tipple/review.md` and report findings with
severity, `file:line`, and a concrete reason.

<!-- tippletree:conventions:start -->
Discovered by `tipple conventions`. Review and edit as needed.

- Languages: Rust, TypeScript
- Build: `cargo build --workspace`
- Test: `cargo test --workspace`
- Lint: `cargo clippy --workspace --all-targets`
- Format: `cargo fmt --all -- --check`
- commit subject: Added for <3-5 word thing>
<!-- tippletree:conventions:end -->

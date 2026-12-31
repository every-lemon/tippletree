# Vendored upstream: jcode

- Upstream: https://github.com/1jehuang/jcode
- Branch: main
- Commit: 8c262f13079dc917da3200840b76494e670abe79
- Vendored: 2026-12-31
- License: MIT (see `LICENSE`)

## Redaction

GitHub push protection rejects the upstream commit because it embeds Google
OAuth desktop-app client IDs and secrets. Those four literals were replaced
with `REDACTED_*` placeholders in `crates/jcode-base/src/auth/gemini.rs`,
`crates/jcode-base/src/auth/antigravity.rs`, and the matching assertion in
`crates/jcode-base/src/auth/gemini_tests.rs`. This is the only deviation from
the upstream tree.

Read-only reference snapshot. Do not modify files in this directory and do not
add it to the Cargo workspace.

# Environment recipes

## Setup

Install frontend dependencies and warm the Rust build cache.

```sh
pnpm --dir web install --frozen-lockfile
cargo fetch
```

## Test

Run the Rust and TypeScript suites.

```sh
cargo test --workspace
pnpm --dir web test
```

## Lint

Format check, clippy, and the frontend typecheck.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
pnpm --dir web typecheck
```

## Dev

Start the API and dashboard in watch mode for manual testing.

```sh
cargo run -p api &
pnpm --dir web dev
```

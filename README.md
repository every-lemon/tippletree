# Tippletree

Tippletree is a single-binary coding agent written in Rust. It brings the
provider layer, agent loop, tools, session store, and configuration into one
core crate that is shared by a command-line frontend, a terminal UI, and an
in-place updater.

This repository is at its bootstrap state: the crate boundaries are in place
and the upstream open-source projects that inform the design are vendored for
reference under [`source/`](source/README.md).

## Workspace layout

| Crate | Kind | Purpose |
| --- | --- | --- |
| `crates/tt-core` | library | Provider layer, agent loop, tools, session store, config |
| `crates/tt-protocol` | library | Wire protocol shared by core and frontends |
| `crates/tt-cli` | binary (`tt`) | Command-line frontend |
| `crates/tt-tui` | library | Terminal UI frontend |
| `crates/tt-update` | library | Self-update support |

All crates are version `0.0.1` and share a single Cargo workspace.

## Building and testing

```sh
cargo build
cargo test
```

The toolchain is pinned in [`rust-toolchain.toml`](rust-toolchain.toml).

## Documentation

- [docs/architecture.md](docs/architecture.md) — crate layering, dependency
  direction, and the order in which upstream behavior is ported.
- [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) — licenses of the upstream
  projects vendored under `source/`.

## License

Tippletree is licensed under the MIT License. See [LICENSE](LICENSE).

## Vendored upstreams

Code under `source/` is read-only reference material. It is not part of the
Cargo workspace and must not be modified. Each folder carries a
`VENDORED.md` recording its upstream URL, branch, and exact commit.

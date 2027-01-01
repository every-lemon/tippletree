# Container environments

A checked-in `.tippletree/environment.toml` runs the `shell` tool inside a
per-task Docker container and lets `tipple container` drive the same container
lifecycle from the CLI.

## `environment.toml`

The file is discovered from the workspace directory or an ancestor and applies
when `remote.target` is `local`. See
[configuration.md](configuration.md) for every key.

```toml
image = "rust:1.93"
workdir = "/workspace"
timeout_ms = 120000

[env]
RUST_BACKTRACE = "1"
```

| Key | Meaning |
| --- | --- |
| `image` | image for the task container |
| `dockerfile` | Dockerfile built once as `tippletree-env-<hash>` and used as the image |
| `compose`, `service` | docker compose file and service for the task container |
| `container` | existing container to `docker exec` into (no start or cleanup) |
| `workdir` | mount point and working directory inside the container (default `/workspace`) |
| `env`, `mounts`, `network`, `extra_args` | runtime extras passed to the container |
| `timeout_ms` | start, build, and command timeout in milliseconds (default `120000`) |

The repository root is bind-mounted at `workdir`, and commands run with
`sh -lc` through `docker exec`. With `compose` and `service`, the task container
comes from `docker compose run --no-deps -d`.

## Shell tool

When the file is present, the `shell` tool starts one container for the task
(`docker run -d --rm ... sleep infinity` or the compose equivalent), executes
every command through `docker exec`, and removes the container when the task
ends. Commands time out after `timeout_ms`, reporting exit code 124.

## CLI

```sh
tipple container status
tipple container status --json
tipple container run cargo test
tipple container run --json echo hi
```

| Command | What it does |
| --- | --- |
| `tipple container status [--cwd <dir>] [--json]` | print the environment file, kind, image/dockerfile/compose service, workdir, timeout, and Docker/daemon availability |
| `tipple container run [--cwd <dir>] [--timeout-ms <n>] [--json] <command...>` | start a task container, run one command inside it, remove the container, and exit with the command's exit code |

`status --json` reports `workspace`, `environment`, `kind`, `image`,
`dockerfile`, `compose`, `service`, `container`, `workdir`, `timeout_ms`,
`docker`, `daemon`, and `runtime_error`. `run --json` reports `container`,
`output`, `exit_code`, and `timed_out`.

A missing `docker` binary or unreachable daemon prints a clean
`container sandbox: ...` error and exits non-zero. With no environment file,
`tipple container run` prints
`no container environment found (create .tippletree/environment.toml)`.

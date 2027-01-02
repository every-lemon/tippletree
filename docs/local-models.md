# Local models

Tipple talks to local model servers through the same provider layer as
hosted APIs. Two runtimes are supported:

- **Ollama** on `http://localhost:11434` (provider name `ollama`)
- **llama.cpp** `llama-server` on `http://localhost:8080` (provider name `llamacpp`)

Both expose an OpenAI-compatible `/v1` endpoint, so no API key is needed and
every feature built on the provider layer (streaming, tools, role routing,
fallbacks) works against them.

## Configuration

Everything local lives in the top-level `[local]` table. The runtime and
endpoint it names are also used for the `ollama` and `llamacpp` provider
entries, so `[providers.llamacpp] base_url` is optional.

```toml
[local]
runtime = "llamacpp"                # auto | ollama | llamacpp
base_url = "http://localhost:8080"  # server root; a trailing /v1 is accepted
model = "qwen2.5-coder"             # model id sent in requests
model_path = "/models/qwen2.5-coder-7b-q4_k_m.gguf"
gpu_layers = -1                     # -ngl: -1 offloads every layer
ctx_size = 32768                    # --ctx-size
threads = 8                         # -t
flash_attn = true                   # --flash-attn
binary = "llama-server"             # override the executable path
extra_args = ["--parallel", "1"]    # appended verbatim
```

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `runtime` | `"auto"` \| `"ollama"` \| `"llamacpp"` | `"auto"` | which local server to target; `auto` picks `llamacpp` when `model_path` is set, the endpoint uses port 8080, or `[providers.llamacpp]` exists without `[providers.ollama]`, otherwise `ollama` (aliases `llama-cpp`, `llama.cpp`, `llama-server`, and `llama` are accepted) |
| `base_url` | string | runtime default | server root (`http://host:port`); also seeds the matching provider endpoint |
| `model` | string | unset | model id used by `tipple local status`, `tipple local use`, and `--alias` for llama.cpp |
| `model_path` | string | unset | GGUF file `llama-server` loads; required to launch llama.cpp |
| `binary` | string | `llama-server` / `ollama` | executable `tipple local launch` runs |
| `gpu_layers` | integer | server default | llama.cpp `-ngl` layer count; `-1` offloads all layers, `0` keeps everything on CPU |
| `ctx_size` | integer | server default | llama.cpp `--ctx-size` context length |
| `threads` | integer | server default | llama.cpp `-t` CPU threads |
| `flash_attn` | bool | `false` | pass `--flash-attn` to llama-server |
| `extra_args` | array of strings | `[]` | extra server arguments appended to the launch command |

`[providers.ollama]` and `[providers.llamacpp]` still take `base_url` and
`max_concurrent` as usual. `[local] base_url` is only consulted when the
provider entry has no `base_url` of its own.

Ollama manages GPU offload itself: it decides how many layers fit in VRAM for
each model, and `gpu_layers` is a llama.cpp knob. `tipple config validate`
warns when `gpu_layers` is set on the Ollama runtime; use `tipple local status`
to see the VRAM the loaded Ollama model actually holds.

## CLI

```sh
tipple local status          # probe the server, show model list and GPU offload
tipple local status --json   # same, machine readable
tipple local launch          # start llama-server / ollama serve with the config
tipple local launch --dry-run
tipple local use             # set default_provider and default_model to local
```

`tipple local status` resolves the runtime and endpoint, probes the server
(`/api/tags`, `/api/version`, `/api/ps` for Ollama; `/v1/models` for
llama.cpp), and prints the configured GPU offload settings. When `runtime` is
`auto` and no custom `[local] base_url` is set, a failed probe falls back to
the other local runtime, so whichever server is running (Ollama or
llama-server) is discovered and its model is picked automatically. It exits
non-zero when neither server is reachable, so it can gate a script:

```text
runtime: llamacpp (auto)
endpoint: http://localhost:8080
reachable: yes
model: qwen2.5-coder (available)
gpu offload: -1 gpu layers, ctx 32768, 8 threads, flash attention
loaded: qwen2.5-coder 4.7 GiB (4.5 GiB vram) ctx 32768
models: qwen2.5-coder (4.7 GiB)
```

`tipple local launch` builds the server command from `[local]` and starts it
detached, printing the command line, pid, and endpoint. For llama.cpp the GPU
offload flags come from the table above:

```sh
llama-server -m /models/qwen2.5-coder-7b-q4_k_m.gguf --host localhost --port 8080 -ngl -1 --ctx-size 32768 -t 8 --flash-attn --alias qwen2.5-coder
```

For Ollama it runs `ollama serve` with `OLLAMA_HOST` set from the endpoint.
Nothing is started when `--dry-run` is passed.

`tipple local use` auto-discovers the running runtime and model when
`runtime = "auto"` and `[local] model` is unset, preferring a model Ollama
reports as loaded and otherwise the first model on the server. When a model
is configured but missing from a reachable server, the command fails and
lists the available model ids. It then writes `general.default_provider`
(the runtime name) and `general.default_model` into `config.toml`, so the next
`tipple run` or TUI session uses the local model without further flags.

## Routing requests by hand

Any of the usual provider selectors work once the server is reachable:

```sh
tipple run --provider llamacpp --model qwen2.5-coder "explain this repo"
tipple run --provider ollama --model qwen2.5-coder:7b "add a test"
```

Local routes can also back role routing or fallback chains through
`[roles]`, for example a `planner` on a hosted model with the `coder` on
`llamacpp/qwen2.5-coder`.

Both local providers count as local for `--offline` (`[general] offline = true`
or `TIPPLETREE_OFFLINE=1`), so offline sessions can still run against Ollama or a
llama-server on localhost.

`tipple local status` takes `--json` for scripts: it prints one JSON object
with `runtime`, `runtime_label`, `endpoint`, `reachable`, `version`, `model`,
`discovered_model`, `gpu_layers`, `ctx_size`, `threads`, `flash_attn`,
`models`, `loaded`, and `error`, and still exits non-zero when the server is unreachable.

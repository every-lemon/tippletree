# Headless `tipple serve --web` walkthrough

`tipple serve --web` also acts as a small HTTP job service, so a script or CI
job can queue a prompt without a browser. Every `/tasks` route needs the access
token: this walkthrough uses a fixed `--token`; pick a long random value
instead of the example.

## 1. Start the server

```sh
export TIPPLE_TOKEN="$(openssl rand -hex 16)"
tipple serve --web --port 8787 --token "$TIPPLE_TOKEN"
```

The first line on stderr is the browser URL:

```text
TippleTree Web UI: http://127.0.0.1:8787/ui?token=...
```

Use `--port 0` to pick a free port and `--host 127.0.0.1` (the default) to stay
local. Add `--model`, `--provider`, or `--agent` to set the defaults new
sessions use.

## 2. Queue a task

```sh
curl -sS -X POST http://127.0.0.1:8787/tasks \
  -H "Authorization: Bearer $TIPPLE_TOKEN" \
  -H "Content-Type: application/json" \
  -d "{\"prompt\": \"Rename the retry flag to attempts\", \"cwd\": \"$PWD\"}"
```

This returns `202` with the queued record:

```json
{"id":"task-1","prompt":"Rename the retry flag to attempts","cwd":"/repo","status":"queued","sessionId":null,"result":null,"error":null,"createdAt":1798850000000}
```

Tasks run FIFO on one worker. `cwd` is optional and defaults to the server's
workspace; a path outside that workspace or a missing directory is rejected
with `400`, and a full queue with `429`.

## 3. Follow the task

```sh
curl -sS -H "Authorization: Bearer $TIPPLE_TOKEN" http://127.0.0.1:8787/tasks/task-1
curl -sS -H "Authorization: Bearer $TIPPLE_TOKEN" http://127.0.0.1:8787/tasks
curl -N -H "Authorization: Bearer $TIPPLE_TOKEN" http://127.0.0.1:8787/tasks/task-1/events
```

`status` moves from `queued` to `running` to `completed` or `failed`; the
finished record carries `sessionId` and `result` (or `error`). The `/events`
stream is the task's session SSE feed and accepts `Last-Event-ID` to replay
missed events. `GET /api/status` reports the same counts under `tasks`.

The task still goes through the normal tool permission gate: answer approval
requests through `POST /api/permission`, or pre-approve the tools the prompt
needs in `.tippletree/config.toml` with `[tools] default = "allow"`.

See [docs/web-ui.md](../docs/web-ui.md#headless-tasks) for the route table and
the security notes on exposing the server beyond localhost.

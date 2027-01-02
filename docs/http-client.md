# HTTP client tool

`http_request` lets the agent call an HTTP API directly instead of shelling out
to `curl`: it builds the request, applies auth from a secret reference, and
returns a response summary with secrets removed.

## Request

| Field | Meaning |
| --- | --- |
| `method` | HTTP method, upper-cased (default `GET`) |
| `url` | `http://` or `https://` URL, checked by the sandbox URL policy |
| `query` | Query parameters as name/value strings |
| `headers` | Request headers as name/value strings |
| `json` | JSON request body |
| `form` | Form-encoded body fields |
| `body` | Raw text body |

Send at most one of `json`, `form`, and `body`; two of them is an argument
error. The single field that is set is sent as given.

`timeout_secs` defaults to 30 and is clamped to 300. `follow_redirects` defaults
to `false`; `true` follows up to five redirects. When the request carries
credentials (`auth`, or an `Authorization`, `Cookie`, `Proxy-Authorization`,
`X-API-Key`, or `API-Key` header), a redirect to a different origin — another
host, another port, or another scheme's default port — is refused instead of
followed, so a token never reaches a service the request did not name; the
error message names the redirect origin (host and port) and never includes the
secret. Same-origin redirects, including `https://example.test:443` to
`https://example.test`, are followed normally. `max_body_bytes` caps the
returned body (default 16 KiB, clamped between 256 bytes and 200 KB) and the
response reports `truncated: true` when the cap bites.

Offline mode (`--offline`, `TIPPLETREE_OFFLINE=1`, or `[general] offline = true`)
refuses the tool before any socket is opened.

## Saved requests

Reusable requests live in TOML files under `.tippletree/http-requests/` in the
project and `~/.config/tippletree/http-requests/` for the user; a project file
wins when both define the same name. The project directory is found by walking
up from the working directory, so a request defined at the repository root is
available from any subdirectory. Each file is a table of named requests:

```toml
[get_user]
description = "Fetch one user"
method = "GET"
url = "https://api.example.test/users/{{id}}"
headers = { Accept = "application/json" }
auth = { kind = "bearer", secret = "env:API_TOKEN" }
params = { id = "1" }
```

`{{name}}` placeholders in `url`, `query`, `headers`, `form`, `body`, and JSON
body strings are filled from the request's `params` defaults and then from the
override passed at call time; a placeholder with no value fails the call and
names the missing parameters.

- Run one from the tool with `request: "get_user"` plus `params: {"id": "42"}`
  in place of the request fields, or from the CLI with
  `tipple http run get_user --param id=42`.
- `tipple http list` prints each saved request's name, method, URL, and
  description; `tipple http show get_user` prints its full definition with
  sensitive header values and auth secrets shown only as their reference.
- A malformed TOML file is reported as a warning and skipped instead of
  breaking the other files.

## Local mock server

`tipple http mock routes.toml [--port N]` serves canned responses from a route
table on `127.0.0.1` (an ephemeral port unless `--port` is given) and prints the
base URL on stderr, so saved requests can be exercised offline:

```toml
[[route]]
method = "GET"
path = "/users/*"
status = 200
headers = { Content-Type = "application/json" }
body = "{\"id\": 42}"
```

- `method` matches case-insensitively; `*`, `ANY`, or an empty value matches any
  method.
- `path` is an exact match or a glob pattern (`/users/*`); the query string is
  ignored when matching.
- A request with no matching route gets `404` with a body naming the method and
  path; `status` defaults to `200`.
- Routes are validated when the table loads: an empty path, a path that does not
  start with `/`, a path carrying a query string, or an invalid glob pattern is
  an error instead of a route that never matches.

The same server is available to tests as `tipple_tools::http_mock::MockServer`:
`start(routes)` binds an ephemeral port, `url(path)` builds request URLs,
`records()` returns the method, path, query, headers, and body of every request
it received, and dropping the server shuts it down.

## Auth and secret references

`auth` names a `kind` and a `secret` reference:

| Kind | Effect |
| --- | --- |
| `bearer` | `Authorization: Bearer <secret>` |
| `basic` | `Authorization: Basic base64(<username>:<secret>)` |
| `header` | custom header named by `auth.header`, value is the secret |

A secret reference is one of:

- `env:NAME` — the value of environment variable `NAME`.
- a key in `[secrets] refs` — the reference is resolved through the configured
  secret manager (`op://…` for 1Password, `bw:<item>[:field]` for Bitwarden), or
  an `env:NAME` value when that is what the ref holds.
- a manager reference written directly (`op://vault/item/field`, `bw:item`).

An unknown reference is an error naming the refs that do exist, so the agent
never silently sends an empty credential.

`auth` replaces any `headers` entry with the same name regardless of casing, so
a request that sets `authorization` in `headers` and also `auth` sends one
`Authorization` header, not two.

## Redaction

Secrets never reach the transcript, tool output, or logs:

- every resolved secret value is replaced with `***` in the response headers,
  the response body, and the final URL;
- `Authorization`, `Proxy-Authorization`, `Cookie`, `Set-Cookie`, `X-API-Key`,
  and `API-Key` response headers are always replaced with `***` and listed in
  `redacted_headers`;
- secrets shorter than four characters are not substituted, so a one-letter
  value cannot mangle the whole body.

The request headers echoed back by the tool display show the masked values,
never the resolved credential.

## Output

Text output shows the status line, the final URL, the response headers, and the
body (JSON bodies are pretty-printed). `format: "json"` returns the same data as
`status`, `url`, `headers`, `body`, `truncated`, and `redacted_headers`.
A non-2xx response is returned as normal output with its status so the agent can
read and branch on it.

## Local mock server

`tipple mock serve` answers HTTP requests from a route table instead of the
network, so requests and tools can be exercised offline.

```toml
# .tippletree/mock-routes.toml
[[routes]]
method = "GET"
path = "/v1/health"
status = 200
body = '{"status":"ok"}'
description = "health check"

[[routes]]
method = "POST"
path = "/v1/items"
status = 201
headers = { X-Mock = "yes" }
body = '{"id":1}'
```

```sh
tipple mock check
tipple mock serve --port 8080
tipple mock serve --routes ./routes.toml --host 127.0.0.1 --port 0
```

Each route needs a `path` starting with `/`; `method` defaults to `*` (any
method, otherwise matched case-insensitively), `status` to 200 and must be in
100-599, `headers` to none, and `body` to empty. Query strings are ignored when
matching. A JSON body without an explicit `content-type` is served as
`application/json`, any other body as `text/plain`.

`serve` prints `mock server listening on http://<addr>` (with `--port 0` the
chosen port is in that line) and logs `METHOD /path -> status` per request
unless `--quiet` is set. A request that matches no route gets a 404 JSON body
naming the method, the path, and every route the server knows, so a typo in a
saved request is easy to spot. `check` validates the table and prints the
routes without binding a socket.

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

Header names must be HTTP token characters and header values may only carry
printable ASCII, spaces, and tabs; a name with spaces or a value with a newline
or other control character is rejected before the request is sent, naming the
header, instead of failing later inside the HTTP client.

Send at most one of `json`, `form`, and `body`; two of them is an argument
error. The single field that is set is sent as given.

`timeout_secs` defaults to 30 and is clamped to 300; `0` is rejected because
there is no unlimited timeout. `follow_redirects` defaults
to `false`; `true` follows up to five redirects. When the request carries
credentials (`auth`, or an `Authorization`, `Cookie`, `Proxy-Authorization`,
`X-API-Key`, or `API-Key` header), a redirect to a different origin — another
host, another port, or another scheme's default port — is refused instead of
followed, so a token never reaches a service the request did not name; the
error message names the redirect origin (host and port) and never includes the
secret. Same-origin redirects, including `https://example.test:443` to
`https://example.test`, are followed normally. `max_body_bytes` caps the
returned body (default 16 KiB, clamped between 256 bytes and 200 KB); reading
stops at the cap instead of downloading the rest of the response, and the
response reports `truncated: true` when it bites.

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
  `tipple http run get_user --param id=42`. Fields given alongside `request`
  (`headers`, `query`, `timeout_secs`, `follow_redirects`, `max_body_bytes`,
  `body`/`json`/`form`, `auth`) override the saved request instead of being
  dropped, and a run-time header replaces a saved header with the same name in
  any casing.
- `tipple http list` prints each saved request's name, method, URL, and
  description; `tipple http show get_user` prints its full definition with
  sensitive header values and auth secrets shown only as their reference.
- `tipple http run` refuses loopback, private, and link-local targets (such as
  `127.0.0.1` or the `169.254.169.254` metadata address) with a clear message;
  pass `--allow-private` to allow them, as a run against the local mock server
  needs.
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

`tipple mock serve [routes] [--host <addr>] [--port <n>] [--quiet]` runs the
same mock server from a table file, `.tippletree/mock-routes.toml` by default,
and `tipple mock check [routes] [--json]` validates a table without binding a
socket. Both `[[route]]` and `[[routes]]` table names are accepted there, and
`serve` prints the listening URL on stderr (with `--port 0` the chosen port is
in that line).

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
  the response body, and the final URL, along with the value of every sensitive
  request header (`Authorization`, `Cookie`, `Proxy-Authorization`,
  `X-API-Key`, `API-Key`) the request sent;
- `Authorization`, `Proxy-Authorization`, `Cookie`, `Set-Cookie`, `X-API-Key`,
  and `API-Key` response headers are always replaced with `***` and listed in
  `redacted_headers`;
- secrets shorter than four characters are not substituted, so a one-letter
  value cannot mangle the whole body.

The request headers echoed back by the tool display show the masked values,
never the resolved credential.

## Output

Text output shows the status line, the final URL, the response headers, and the
body (JSON bodies are pretty-printed). Response headers are capped at 64 headers
and 8 KiB: when a server sends more, the extra headers are dropped and the
output switches to `headers (first N shown, the rest omitted):`, with
`headers_truncated: true` in `format: "json"` output. `format: "json"` returns the same data as
`status`, `url`, `headers`, `body`, `truncated`, and `redacted_headers`.
A non-2xx response is returned as normal output with its status so the agent can
read and branch on it. A body that is not valid UTF-8 (an image or archive, for
example) is summarised as `[binary body: N bytes; not valid UTF-8]` instead of
being decoded into replacement characters; a UTF-8 body cut mid-character by
`max_body_bytes` keeps the valid prefix.

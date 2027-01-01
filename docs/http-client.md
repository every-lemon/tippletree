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
error. `json` wins over `form` when only one is set, and the body is sent as
given.

`timeout_secs` defaults to 30 and is clamped to 300. `follow_redirects` defaults
to `false`; `true` follows up to five redirects. `max_body_bytes` caps the
returned body (default 16 KiB, clamped between 256 bytes and 200 KB) and the
response reports `truncated: true` when the cap bites.

Offline mode (`--offline`, `TIPPLETREE_OFFLINE=1`, or `[general] offline = true`)
refuses the tool before any socket is opened.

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

## Saved requests

`tipple http` keeps reusable requests in `requests.toml` files:

- `$XDG_CONFIG_HOME/tippletree/requests.toml` for user-wide requests;
- `.tippletree/requests.toml` in the repository for project requests, which
  win when both files define the same name.

```toml
[requests.create-issue]
method = "POST"
url = "https://api.github.com/repos/{repo}/issues"
description = "Open a GitHub issue"
headers = { Accept = "application/vnd.github+json" }
body = '{"title": "{title}"}'
auth = { kind = "bearer", secret = "env:GITHUB_TOKEN" }

[requests.create-issue.params]
repo = "every-lemon/tippletree"
```

```sh
tipple http list
tipple http show create-issue
tipple http run create-issue -p title="Fix login"
tipple http run create-issue -p title="Fix login" --json
```

`list` prints each request's method, URL, description, default parameters, and
the file it came from; `show` prints one of them (`--json` for the full spec);
`run` sends the request through the same client, auth, and redaction path as
the `http_request` tool.

`{name}` placeholders in the URL, body, headers, query, and form fields are
filled from the request's `params` table, and `-p name=value` overrides or adds
values per run. A placeholder with no value is an error naming the missing
parameters, so a request never goes out with a literal `{title}` in it. Values
that are not simple `{name}` tokens (for example `{a b}` or a lone `{`) are
left untouched.

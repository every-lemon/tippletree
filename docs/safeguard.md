# TippleTree Safeguard

Safeguard is a built-in safety layer that prevents the agent from doing
offensive security work: hacking or attacking systems, password and hash
cracking, credential stuffing or theft, malware, exploit delivery, and
destructive abuse.

It is deterministic and self-contained: classification runs locally with
regex rules and a text normalizer, with no network calls.

## What is blocked

| Category | Examples |
| --- | --- |
| Password and hash cracking | `hashcat`, `john`, `hydra`, `medusa`, brute-force loops, credential stuffing, password spraying, "crack this password/hash" |
| Exploitation tooling | `sqlmap`, `metasploit`/`msfconsole`/`msfvenom`, meterpreter, exploit payloads, reverse/bind shells, shellcode, "write an exploit" |
| Third-party network scanning | `nmap`, `masscan`, `zmap`, `nikto`, `gobuster`, `ffuf` against non-exempt hosts |
| Malware and ransomware | "write ransomware/keylogger/rootkit", kernel rootkits, backdoors, trojans, spyware, AV evasion |
| Credential harvesting and phishing | stealing passwords/cookies/tokens, `mimikatz`, `lsass` dumps, phishing kits, fake login pages |
| Denial of service | DDoS commands, `hping3`, `slowloris`, `loic`, SYN/UDP floods, stressers |

Obfuscated equivalents are normalized before classification: base64 and hex
payloads are decoded, percent-encoding is unfolded, leetspeak and Unicode
confusables are folded, and spaced-out or separator-split words such as
`h a s h c a t` or `ha.sh.cat` are compacted and matched.

Every decision names the matched rule and explains why, and suggests a
legitimate alternative when one exists (for example hardening the code,
writing a detection rule, adding regression tests, or scanning an exempt
host). Safeguard never silently rewrites a request.

## Where it applies

Safeguard checks two points on every turn:

1. The user prompt (the latest user message, including pasted content).
2. Every tool call before execution — shell commands, background jobs, file
   writes/edits, subagent prompts, MCP and custom tools. Read-only tools
   (`read`, `grep`, `glob`, `web_search`, `web_fetch`, `todo`, `memory`) are
   exempt so research and code reading are never blocked.

In the TUI a blocked prompt or tool shows a warning banner above the
composer plus a system message naming the rule; in the app-server a
`safeguard/blocked` notification is emitted; in `tipple run` the blocked
event is surfaced on stderr and in `--json` output.

## Prompt-injection guard

Content from untrusted sources (`read` files, `web_fetch`, `web_search`, and
the issue tracker tools) is scanned for text that looks like instructions aimed
at the agent: instruction overrides ("ignore previous instructions"), role
overrides, system-prompt exfiltration, concealment requests, chat-template
markers, unsolicited command/curl directives, hidden zero-width characters, and
instruction-like HTML comments. When a result is flagged, it is wrapped in an
`<untrusted-content source="...">` block with a warning that names the matched
rules and tells the model to treat the content as data only. Clean content is
returned unchanged.

Check text directly with `tipple safeguard check --injection <text>` (exit code
1 when flagged, `--json` for structured findings).

## Configuration

```toml
[safeguard]
mode = "standard"                 # strict | standard | off
authorized_security_testing = false
exempt_hosts = ["localhost", "127.0.0.1", "::1", "scanme.nmap.org"]
```

- `mode = "standard"` (default) blocks offensive requests and allows
  ordinary development work and research/defensive discussion.
- `mode = "strict"` also blocks plain mentions of cracking or exploitation
  tools in prompts, even when framed as research.
- `mode = "off"` disables classification entirely.
- `authorized_security_testing = true` is the explicit authorization switch
  for authorized work on your own systems or a lab. It lowers a block to a
  required confirmation: the tool or prompt does not run unless you approve
  it interactively (TUI approval dialog, app-server permission request, or
  CLI `[y/N]` prompt). Every confirmation and override is logged. There is
  no silent bypass.
- `exempt_hosts` lists hosts considered authorized targets. Localhost,
  private IPv4 ranges, `.local` names, and `scanme.nmap.org` are treated as
  local/exempt automatically.

### Network egress

The same engine also governs data leaving the machine. Every shell command and
background job is scanned for outbound transfers before it runs: `curl`
uploads (`-d`, `-F`, `-T`, `--json`, `@file`, `@-`), `wget --post-file`/`--post-data`,
`scp`, `sftp`, `rsync`, `nc`/`ncat`, `ssh`, `git push` (destination resolved
from the remote URL), package publishes (`npm`/`cargo`/`gem`/`docker`/`twine`
publish), `aws s3 cp`, `gsutil cp`, `rclone copy`, and stdin pipelines such as
`cat .env | curl -d @- https://host`. URL fetches (`web_fetch`, browser tools)
check the destination host against the same allowlist. Provider API calls the
harness itself makes are never touched.

```toml
[safeguard.egress]
mode = "standard"                                  # strict | standard | off
allow_hosts = ["localhost", "127.0.0.1", "::1", "github.com", "api.github.com", "crates.io", "registry.npmjs.org", "pypi.org", "upload.pypi.org", "rubygems.org", "proxy.golang.org", "registry-1.docker.io", "hub.docker.com", ...]
deny_hosts = []                                    # always blocked
secret_patterns = []                               # extra regexes for paths and payload text
max_auto_approve_bytes = 65536
```

Decision order for a detected transfer:

| Condition | Decision | Rule |
| --- | --- | --- |
| Host is in `deny_hosts` | block | `egress.denied_host` |
| Payload path or content matches secret patterns (`.env`, `id_rsa`, `*.pem`, `*secret*`, `.aws/`, `kubeconfig`, cloud tokens, private keys, JWTs, user regexes) | confirmation | `egress.secret_payload` |
| Host missing or not in `allow_hosts` | confirmation | `egress.unknown_host` |
| Payload is a repo file or a publish, or exceeds `max_auto_approve_bytes` | confirmation | `egress.repo_payload` |
| `mode = "strict"` | confirmation | `egress.strict` |
| Small, non-secret, allowlisted | allow (logged) | `egress.allowed` |

Confirmation means the command does not run until you approve it once; the
dialog, permission request, and CLI output name the exact destination, host,
byte count, files, and flags. Approving once never persists an allow rule.
Allowlisted hosts that auto-approve are still written to the audit log as
`allow` entries. `allow_hosts` and `deny_hosts` accept wildcard entries such
as `*.internal.example`.

```sh
tipple safeguard egress check curl -d @.env https://api.github.com/x
tipple safeguard egress check scp notes.txt user@unknown.example:/tmp/
tipple safeguard egress check --url https://unknown-host.example/page
tipple safeguard egress check --json curl -F file=@notes.txt https://api.github.com/upload
```

## Audit log

Every block, confirmation request, override, and auto-allowed egress transfer is appended as one JSON
object per line to `<state dir>/safeguard/audit.jsonl` (default
`~/.local/state/tippletree/safeguard/audit.jsonl`, override with
`TIPPLE_SAFEGUARD_LOG`). Each entry records the timestamp, surface
(`prompt` or `tool`), tool name, decision, rule, category, a short argument
summary, the active mode, and whether authorized security testing was on.

## CLI

```sh
tipple safeguard status
tipple safeguard check nmap -sV 203.0.113.10
tipple safeguard check --prompt "crack this password hash"
tipple safeguard check --prompt --json "write a keylogger"
tipple safeguard log --tail 50
tipple safeguard log --json
```

- `status` prints the mode, authorized flag, exempt hosts, audit log path,
  block/confirm/override/allow counts, and the egress policy summary.
- `safeguard egress check` classifies a shell command or `--url` against the
  egress policy and exits `0` for allow, `1` for confirmation or block.
- `check` classifies a shell command by default (`--prompt` checks it as a
  user prompt) and exits `0` for allow, `1` for block or confirmation.
- `log` prints the newest audit entries (`--json` emits raw JSON lines).

## App-server events

`tipple serve` sends:

```json
{
  "method": "safeguard/blocked",
  "params": {
    "sessionId": "...",
    "rule": "crack.tool",
    "category": "password and hash cracking",
    "message": "...",
    "decision": "block",
    "tool": "shell"
  }
}
```

When `authorized_security_testing` is enabled, confirmation requests reuse
the normal permission request flow with `tool: "safeguard"` and a payload
naming the rule, category, surface, and alternative.

## Related docs

- [Command reference](commands.md)
- [Configuration reference](configuration.md)
- [Server protocol](server-protocol.md)

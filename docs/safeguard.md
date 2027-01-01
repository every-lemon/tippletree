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

## Audit log

Every block, confirmation request, and override is appended as one JSON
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
  and block/confirm/override counts.
- `check` classifies a shell command by default (`--prompt` checks it as a
  user prompt) and exits `0` for allow, `2` for block or confirmation.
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

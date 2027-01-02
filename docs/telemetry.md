# Telemetry and bug bundles

Tipple keeps lightweight **local telemetry** to help diagnose usage
patterns and failures. Events are appended as JSON lines to
`$XDG_STATE_HOME/tippletree/telemetry/events.jsonl` (portable mode:
`tippletree-data/state/telemetry/events.jsonl`) and never leave the machine.
No prompt content, file contents, or environment variables are recorded.

## Events

Each event records a Unix timestamp, a kind, a name, and optional fields:

```json
{"ts":1767225600,"kind":"command","name":"run"}
```

CLI commands record a `command` event. Recording only happens while
`[telemetry] enabled` is true (the default); set it to false with
`tipple config set telemetry.enabled false` or `[telemetry] enabled = false`.
The file is trimmed to the most recent 5,000 events once it passes 10,000 lines
(or 2 MB, whichever comes first).

## CLI

```sh
tipple telemetry
tipple telemetry summary
tipple telemetry summary --json
tipple telemetry clear
```

- `status` (the default) prints whether telemetry is on, the file path, the
  event count, and the top event names.
- `summary` groups events by kind and name, with the time span; `--json` emits
  the same summary as JSON.
- `clear` deletes the event file and prints `cleared <path>`, or `no telemetry events at <path>` when there is nothing to delete.

## Bug bundles

`tipple bug bundle [--out <path>]` writes a gzip-compressed tar archive
(default `<state dir>/bug-bundle.tar.gz`) with everything needed to diagnose a
problem, already redacted:

| File | Contents |
| --- | --- |
| `README.txt` | what is in the bundle |
| `doctor.txt` | `tipple doctor` report (paths, providers without keys, reachability) |
| `config.toml` | effective config with every secret replaced by `<redacted>` |
| `environment.json` | version, OS, architecture, portable flag, config/state paths |
| `telemetry.txt` | local telemetry summary |
| `log.txt` | tail (200 lines) of the newest log file under `logs/`, with configured secrets, sensitive environment values, and `Bearer` tokens replaced by `[REDACTED]` |

Session transcripts, shell history, credentials, and shell environment dumps
are never included. Share the archive only deliberately; review `doctor.txt`
and `log.txt` first if your paths or filenames are sensitive.

## Related docs

- [Configuration reference](configuration.md)
- [Command reference](commands.md)
- [Security](security.md)

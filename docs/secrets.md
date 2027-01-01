# Secret managers

Provider API keys can live in 1Password or Bitwarden instead of
`config.toml`. TippleTree stores only a reference in the config file and asks
the vendor CLI for the value when a provider needs its key.

## Configuration

```toml
[secrets]
provider = "auto"          # auto | onepassword | bitwarden | off

[secrets.refs]
anthropic = "op://Private/Anthropic/credential"
openai = "bw:openai-api-key"
```

| Key | Meaning |
| --- | --- |
| `provider` | `auto` allows whichever manager a reference names; `onepassword` or `bitwarden` restricts lookups to that one; `off` disables them |
| `refs` | provider name → reference (`op://vault/item/field`, `bw:<item>`, or `bw:<item>:<field>`) |

References:

- **1Password** — `op://vault/item/field` runs `op read op://vault/item/field`.
  The `op` CLI must be installed and signed in, or `OP_SERVICE_ACCOUNT_TOKEN`
  must be set for a service account.
- **Bitwarden** — `bw:<item>` runs `bw get password <item>`, and
  `bw:<item>:<field>` runs `bw get <field> <item>`. The CLI must be installed
  and unlocked with `BW_SESSION` exported.

## Lookup order

When a provider resolves its key, TippleTree checks:

1. `<PROVIDER>_API_KEY` in the environment
2. the active secret store (OS keychain, else `secrets.toml`)
3. the `[secrets] refs` entry for that provider
4. `providers.<name>.api_key` in `config.toml`

The first non-empty value wins, so a secret manager entry works alongside
existing keys without moving them. Values read from a manager are held in
memory for the process and never written back to disk.

## Checking the setup

```sh
tipple config validate
tipple auth status
```

`tipple config validate` reports an unknown `secrets.provider` and any
reference that is neither `op://...` nor `bw:...`. `tipple auth status` prints
the resolved source per provider, showing `1password (op://…)` or
`bitwarden (bw:…)` when a reference is configured and nothing earlier in the
order resolves the key.

Lookups fail quietly at runtime — an unreachable manager or a missing CLI
leaves the provider unresolved, which surfaces as the usual missing-key error
for that provider.

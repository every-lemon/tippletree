# Capability probing

The `probe_capabilities` agent tool reports what a model can do before a task
depends on it:

- context window in tokens
- maximum output tokens when known
- tool-calling support
- image input support
- input/output pricing when known

Pass `provider` and `model` explicitly, or rely on `[general] default_provider`
and `general.default_model`:

```json
{
  "provider": "anthropic",
  "model": "claude-sonnet-4-5"
}
```

The tool reads the curated model catalog and the provider image-capability
table, so it works offline without calling a provider API. Unknown models
report zero/unknown context and pricing, and unknown providers report no tool
or image support.

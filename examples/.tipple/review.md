# Review checklist

- [ ] Changes are covered by a test, or the pull request says why they cannot be
- [ ] Error paths return actionable messages and never leak secrets or tokens
- [ ] No `unwrap()` or `expect()` on untrusted input in request handlers
- [ ] Public API or configuration changes update the docs and CHANGELOG
- [ ] New configuration knobs are documented with their default value
- [ ] User-facing strings are clear and free of internal paths

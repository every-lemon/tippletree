---
name: security-audit
description: Defensive review of a change for security issues
---
Review $ARGUMENTS for injection, missing authorization checks, unsafe
deserialization, path traversal, and secret leakage. Report each finding with
severity, file:line, and a suggested fix. Stay defensive: do not run scanning
or exploit tooling.

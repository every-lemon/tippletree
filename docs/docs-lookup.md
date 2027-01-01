# Documentation lookup

The `docs_lookup` tool fetches documentation pages and returns the readable
text with a source citation, or searches the project's own markdown docs and
cites file and line.

## Sources

| `source` | What it reads | Citation |
| --- | --- | --- |
| `std` | Rust standard library items on doc.rust-lang.org | `source: https://doc.rust-lang.org/...` |
| `crate` | Crate items on docs.rs | `source: https://docs.rs/<crate>/<version>/...` |
| `project` | `docs/*.md`, `README.md`, `CHANGELOG.md`, `TIPPLE.md`, and `.tippletree/{agents,commands,skills}` markdown | `path:line (heading)` |
| `auto` (default) | `std::` paths and common prelude names go to `std`; other `::` paths or an explicit `crate` go to `crate`; plain words search project docs | as above |

## Standard library and crate items

```json
{"query": "std::collections::HashMap"}
{"query": "HashMap"}
{"query": "serde::Serialize"}
{"crate": "tokio", "query": "time::sleep", "source": "crate"}
```

Paths without a kind (`struct`, `enum`, `trait`, `fn`, `macro`, `type`,
`constant`, `union`, `mod`) are tried in that order until a page answers, so
`std::option::Option` resolves to the enum page and `std::thread::spawn` to the
function page. Common prelude names (`Vec`, `String`, `Option`, `Result`,
`HashMap`, `Arc`, `Iterator`, `Display`, `PathBuf`, and others) resolve without
a module path.

The reply starts with the citation, then the page title, then the text of the
page's `<main>` section rendered from HTML to readable text:

```
source: https://doc.rust-lang.org/std/collections/struct.HashMap.html
title: HashMap in std::collections - Rust

HashMap
A hash map implemented with quadratic probing and SIMD lookup.
...
```

Options:

- `version`: docs.rs version, default `latest`.
- `max_chars`: cap on returned page text, default 6000, maximum 20000.
- `crate`: crate name when the query is a bare item (for example `crate:
  "tokio"`, `query: "time::sleep"`).
- `base_url`: overrides the documentation origin (`https://doc.rust-lang.org`
  for std, `https://docs.rs` for crates) for local rustdoc builds, mirrors, or
  offline test servers; it must be an `http://` or `https://` URL.

Requests go through the same sandbox web policy as `web_fetch`, follow up to
four redirects, time out after 15 seconds, and refuse responses larger than
800 KB. Missing pages and HTTP errors come back as a tool error naming the last
attempted URL.

## Project docs

```json
{"query": "notebook execute", "source": "project", "limit": 5}
```

Every term must appear on the matching line (case-insensitive). Each match is
cited as `path:line` with the nearest preceding markdown heading and the
matching line text, capped at `limit` matches (default 8, maximum 25) and 2000
scanned files. Use this before writing new docs or to answer "how does this
project do X" questions with exact references.

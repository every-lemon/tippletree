# Structural search and AST edits

Tipple bundles tree-sitter grammars for Rust, TypeScript/JavaScript,
Python, and Go, exposing structure-aware search and editing tools. Unlike
text grep, queries match syntax nodes, so they ignore comments, formatting,
and similar-looking strings.

## `ast_search` tool

Runs a tree-sitter S-expression query over matching source files and returns
captures.

| Argument | Meaning |
| --- | --- |
| `query` | tree-sitter query with named captures, e.g. `(function_item name: (identifier) @name)` |
| `path` | optional workspace-relative file or directory to limit the search |
| `glob` | optional workspace-relative glob filter, e.g. `src/**/*.ts` |

Each match reports `file`, 1-based `line` and character-based `column` (multi-byte
characters count once), `capture`, node `kind`,
and the captured `text`. Results are capped at 400 matches, and files in
`.git`, `node_modules`, `target`, `.tipple`, and `.venv` are skipped.

```json
{"query": "(function_item name: (identifier) @name)", "glob": "src/**/*.rs"}
{"query": "(function_declaration name: (identifier) @fn)", "path": "web/app.ts"}
{"query": "(class_definition name: (identifier) @class)", "glob": "**/*.py"}
```

## `ast_edit` tool

AST-aware edits in two modes:

### `replace`

Replaces the node of a chosen capture with a template. Template placeholders
`{capture}` expand to the text of sibling captures in the same match.

```json
{
  "action": "replace",
  "path": "src/lib.rs",
  "query": "(function_item name: (identifier) @name)",
  "capture": "name",
  "replacement": "renamedFn"
}
```

### `rename`

Renames identifier nodes whose text matches `from` to `to`, either in one
`path` or across all supported files matched by `glob`. Both names must be
identifier-shaped (a letter or `_` followed by letters, digits, or `_`); a blank or ill-formed name is
rejected before any file is touched.

```json
{"action": "rename", "path": "app.ts", "from": "oldName", "to": "newName"}
{"action": "rename", "glob": "src/**/*.py", "from": "old_name", "to": "new_name"}
```

Both modes accept `"write": false` to preview the changes without touching
files; results list every change with 1-based line and character-based column. `ast_edit` uses
the default tool permission (like `write` and `edit`), while `ast_search` is
allowed by default.

## Supported languages

| Language | Extensions |
| --- | --- |
| Rust | `.rs` |
| TypeScript / JavaScript | `.ts`, `.tsx`, `.mts`, `.cts`, `.js`, `.jsx`, `.mjs`, `.cjs` |
| Python | `.py`, `.pyi` |
| Go | `.go` |

The `.tsx` and `.jsx` files use the TSX grammar. Paths must stay inside the
workspace.

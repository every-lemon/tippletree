# Data tools

Two built-in tools cover working with tabular data: `sql` runs SQL queries
against local SQLite files and PostgreSQL or MySQL servers, and `csv` reads,
summarizes, filters, and previews CSV files.

## `sql`

The connection string selects the engine:

| Connection | Engine | Driver |
| --- | --- | --- |
| `data/app.db`, `/tmp/x.sqlite`, `sqlite://data/app.db` | SQLite | `python3`'s built-in `sqlite3` module |
| `postgres://user:pass@host:5432/db`, `postgresql://...` | PostgreSQL | `psql` on `PATH` |
| `mysql://user:pass@host:3306/db`, `mariadb://...` | MySQL/MariaDB | `mysql` on `PATH` (`MYSQL_PWD` for the password) |

### Querying

```json
{
  "connection": "data/app.db",
  "query": "SELECT name, score FROM users ORDER BY score DESC LIMIT 10",
  "format": "table"
}
```

- `action`: `query` (default), `tables`, `schema`, or `indexes`.
- `format`: `table` (aligned columns), `json` (array of row objects), or `csv`.
- `max_rows`: row cap, default 200, maximum 5000; a truncation note is added
  when more rows were available.
- `timeout_ms`: query timeout, default 30000, maximum 300000.

Statements that modify data (`INSERT`, `UPDATE`, `DELETE`, `CREATE`, `DROP`,
`ALTER`) run and commit; the result reports `affected_rows`. Read-only
statements (`SELECT`, `PRAGMA`, `EXPLAIN`, `WITH`, `VALUES`) and the `tables`
and `schema` actions only need read access to a SQLite file under the sandbox;
other statements need write access.

`tables` lists table and view names. `schema` lists columns with their type,
not-null flag, default, and primary-key position for SQLite, or the
`information_schema` equivalents for PostgreSQL and MySQL. `indexes` lists
each index with its table, name, uniqueness, and indexed columns: SQLite skips
internal `sqlite_autoindex_*` entries, PostgreSQL reads `pg_indexes` with the
index definition, and MySQL rows carry one indexed column each.

Errors from the engine (missing tables, syntax errors, failed logins) come back
as tool errors with the engine message.

### SQLite notes

SQLite files are opened by `python3`, which the sandbox runs with its scrubbed
environment when a sandbox is active. A relative connection path resolves
against the workspace root.

## `csv`

Reads a CSV file (UTF-8, up to 64 MiB, default comma delimiter, header row by
default) and supports four actions:

- `summary` (default): row and column counts plus per-column type inference
  (`integer`, `float`, `boolean`, `string`, `empty`), null count, distinct
  count, top five values, and `min`/`max`/`mean`/`median` for numeric columns.
  Empty cells and `null`/`NA`/`NaN`/`none` count as nulls.
- `head` / `rows`: the first `limit` rows (default 20, maximum 5000).
- `filter`: rows matching every entry in `filters`, optionally sorted with
  `sort_by` and `descending`, then limited and projected to `columns`.

```json
{
  "path": "sales.csv",
  "action": "filter",
  "filters": [
    {"column": "region", "op": "eq", "value": "west"},
    {"column": "amount", "op": "gte", "value": "100"}
  ],
  "sort_by": "amount",
  "descending": true,
  "columns": ["date", "amount"],
  "limit": 25,
  "format": "table"
}
```

Filter operators: `eq`, `ne`, `gt`, `gte`, `lt`, `lte` (numeric comparison
when both sides parse as numbers, otherwise lexicographic), `contains`,
`startswith`, `endswith`, and `regex`. `format` selects `table`, `json`, or
`csv` row output; the `summary` action additionally supports `json`.

Options: `delimiter` (single character, default `,`), `has_header` (default
true; when false columns are named `column_1`, `column_2`, ...), `columns` to
restrict summary or projected output. Output is capped at 40000 characters.

## Limits and permissions

Both tools run through the sandbox path checks (`csv` and SQLite reads need
read access inside the workspace) and report friendly errors when a client
binary such as `psql` or `mysql` is missing. Credentials in connection URLs are
never echoed back in tool output; only the engine name is shown.

# Data tools

Three built-in tools cover working with tabular data: `db_query` runs read-only
SQL against configured SQLite and PostgreSQL databases, `sql` runs SQL queries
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

## `db_query`

`db_query` is the read-only counterpart to `sql`. Its `connection` is either a
name from `[databases.<name>]` in `config.toml` (the same connections `tipple
db` uses) or a direct SQLite path / `postgres://` URL, and its `sql` argument
is the statement to run:

```json
{
  "connection": "readonly",
  "sql": "SELECT id, name FROM users ORDER BY id LIMIT 20",
  "format": "json",
  "max_rows": 100
}
```

- Only read statements are accepted: `SELECT`, `VALUES`, `SHOW`, `DESCRIBE`,
  `EXPLAIN`, read-only `PRAGMA` lookups, and `WITH` queries without modifying
  keywords. Anything else, including multi-statement input that contains a
  write, is refused with `db_query is read-only`.
- Statements run through the same read-only guard as `tipple db query`: SQLite
  is opened read-only with `query_only = ON`, PostgreSQL sessions use
  `default_transaction_read_only = on`, and connections with
  `read_only = false` are still never written to by this tool.
- `format` is `table` (default), `json`, or `csv`; `max_rows` defaults to 200
  (maximum 5000) and reports truncation; `timeout_ms` defaults to 30000
  (maximum 300000).
- SQLite paths must resolve inside the workspace sandbox, and `db_query` is
  denied in safe mode like the other network and database tools; approval
  follows the usual `[tools.permissions]` policy (`tools.permissions.db_query`).
  Connection credentials are redacted in the connection label and errors.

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

Options: `delimiter` (single character, default `,`; an empty or multi-character
value fails with `delimiter must be a single character`), `has_header` (default
true; when false columns are named `column_1`, `column_2`, ...), `columns` to
restrict summary or projected output. Output is capped at 40000 characters.

## `tipple db`

The `tipple db` command line wraps SQLite and PostgreSQL clients with
introspection, a read-only query runner, and migration drafting. A target is
either a connection name from `[databases.<name>]` in `config.toml` or a
SQLite path / `postgres://` URL given directly.

```sh
tipple db list
tipple db introspect app
tipple db introspect app --json
tipple db query app "SELECT id, name FROM users ORDER BY id" --max-rows 20 --format table
tipple db query app "UPDATE users SET name = 'Ada' WHERE id = 1" --write
tipple db migrate app --schema schema.sql
tipple db migrate app --schema schema.sql --apply
```

- `list` shows configured connections with their engine, redacted target, and
  read-only state (`--json` for machine output).
- `introspect` reports tables, columns, and indexes. SQLite reads `sqlite_master`,
  `PRAGMA table_info`, and `PRAGMA index_list`; PostgreSQL reads
  `information_schema` and `pg_indexes`.
- `query` defaults to read-only: non-read statements are refused unless
  `--write` is passed on a connection with `read_only = false`. The guard only
  accepts `SELECT`, `VALUES`, `SHOW`, `DESCRIBE`, `EXPLAIN`, read-only `PRAGMA`
  lookups, and `WITH` queries without modifying keywords; `PRAGMA` assignments,
  `ATTACH`/`DETACH`, transaction statements, and multi-statement input are
  rejected. SQLite additionally opens the file in read-only mode with
  `PRAGMA query_only = ON`, and PostgreSQL sessions run with
  `default_transaction_read_only = on`. Rows are capped with `--max-rows`
  (default 200, maximum 5000) and reported as truncated when more were
  available; `--format` accepts `table`, `json`, or `csv`; `--timeout-ms`
  (default 30000, maximum 300000) cancels a query that runs too long.
- `migrate` reads a desired schema file and diffs it against the live schema,
  drafting `CREATE TABLE`, `CREATE INDEX`, and `ALTER TABLE ... ADD COLUMN`
  statements. Columns and tables that exist only in the database are listed as
  warnings and never dropped. It is a dry run unless `--apply` is passed on a
  read-write connection.

Credentials in connection URLs are redacted everywhere (`user:***@host`, and
`password=`/`token=` query parameters), including error messages.

## Limits and permissions

Both tools run through the sandbox path checks (`csv` and SQLite reads need
read access inside the workspace) and report friendly errors when a client
binary such as `psql` or `mysql` is missing. Credentials in connection URLs are
never echoed back in tool output; only the engine name is shown.

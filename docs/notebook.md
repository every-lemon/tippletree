# Notebooks

The `notebook` tool reads Jupyter notebooks (`.ipynb`, nbformat 4) and executes
their code cells with the local `python3` interpreter, capturing stdout,
stderr, the trailing expression value, and errors and writing them back into
the file.

## Reading

```json
{"path": "analysis/demo.ipynb"}
```

`action` defaults to `read`. The result lists each cell by 0-based index with
its type, execution count, source, and stored outputs:

```
notebook: analysis/demo.ipynb (nbformat 4.5, 3 cells, kernel python3)

[0] markdown
  # Sales analysis

[1] code (execution_count=2)
  import pandas as pd
  outputs:
    stream/stdout: loaded 1200 rows
```

Pass `cells` (an array of 0-based indices) to read only selected cells.

## Executing

```json
{"path": "analysis/demo.ipynb", "action": "execute", "cells": [1, 2], "timeout_ms": 60000}
```

Without `cells`, every code cell runs in order. The cells share one Python
namespace, so variables defined in an earlier cell are visible later.
Execution stops at the first failing cell; the remaining cells are left
untouched. Captured outputs replace the previous outputs of each executed cell,
`execution_count` advances from the notebook's highest existing count, and the
updated notebook is written back as formatted JSON.

- `write_back`: set to `false` to capture outputs in the tool result without
  modifying the file (the path is then only checked for read access).
- `timeout_ms`: total execution timeout, default 120000 ms, capped at 600000 ms.

The result reports each executed cell:

```
notebook: analysis/demo.ipynb

[1] ok execution_count=2
stdout:
loaded 1200 rows

[2] error execution_count=3
error: ZeroDivisionError: division by zero
...

stopped after error in cell 2; remaining cells were not executed
```

Notebook outputs map to nbformat records: `stream` for stdout and stderr,
`execute_result` for the trailing expression (its `text/plain` repr), and
`error` for exceptions with the traceback lines.

## Limits

- Notebook files up to 16 MiB are read; tool output is truncated at 40000
  characters.
- The interpreter is the `python3` on `PATH`, run with the sandbox's scrubbed
  environment when a sandbox is active.
- IPython-only syntax (line or cell magics such as `%matplotlib` or `%%bash`)
  is not interpreted; such a cell fails with a syntax error. Use the `shell`
  tool for shell steps next to the notebook.
- Execution has no kernel state between tool calls; rerun the cells that
  define the variables you need, and `cells` lets you run that subset.

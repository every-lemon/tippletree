# Generated tool reference

Generated from the built-in tool registry by `tipple docs generate`. Do not edit this
file by hand; rerun `tipple docs generate` after adding or changing a tool.

| Tool | Permission | Description |
| --- | --- | --- |
| `apply_patch` | allow | Apply a unified diff patch that adds, updates, or deletes workspace files |
| `ast_edit` | from config | Apply AST-aware edits: replace a query capture with a template, or rename an identifier across matched files |
| `ast_search` | allow | Run a tree-sitter structural query across Rust, TypeScript/JavaScript, Python, or Go files and return capture matches |
| `background_jobs` | from config | Start and manage shell commands that keep running after the turn: start a job, list jobs, read its output tail, wait for completion, or kill it |
| `bisect` | from config | Bisect git history in throwaway worktrees with a failing test command to find the commit that introduced a failure, returning the culprit diff and revert hint |
| `browser` | from config | Drive a headless Chromium/Chrome browser over the DevTools protocol: navigate, click, type, evaluate scripts, read text, wait for selectors, set the viewport, and capture screenshots |
| `cargo_task` | ask | Run a Cargo task: build, check, test, clippy, or fmt with structured diagnostics |
| `code_search` | from config | Search the workspace's tree-sitter symbol index: ranked matches across symbols, file paths, and content lines, rebuilt incrementally |
| `coverage` | allow | Run the project coverage tool (cargo llvm-cov, pytest-cov, go cover, jest coverage, or a configured command) and summarise line coverage |
| `csv` | from config | Analyze a CSV file: column summaries with types and numeric stats, preview rows, or filter, sort, and project rows |
| `db_query` | from config | Run a read-only SQL query against a SQLite or PostgreSQL database: a [databases.<name>] connection from config.toml, a SQLite file path, or a postgres:// URL; writes are refused and calls follow the configured tool policy |
| `debug_breakpoint` | allow | Set, clear, or list breakpoints in the active debug session |
| `debug_inspect` | allow | Inspect a debug session: stack frames, local variables, evaluate an expression, or manage watches |
| `debug_launch` | from config | Launch a debug session (LLDB for Rust/C/C++, debugpy for Python, js-debug for Node) and return the session id |
| `debug_step` | allow | Resume or step a debug session: continue, next, stepIn, stepOut, or pause |
| `debug_stop` | allow | Terminate the active debug session cleanly |
| `dependency_audit` | allow | Run the project dependency audit (cargo audit, npm audit, pip-audit, or a configured command) and return known vulnerabilities with severity, fixed versions, and advisory links |
| `docs_lookup` | from config | Look up and cite documentation: Rust std items on doc.rust-lang.org, crate items on docs.rs, or sections of the project's own markdown docs |
| `edit` | from config | Replace an exact string in a file |
| `fix_build` | ask | Run the project's build check, apply the project's automatic fixer (cargo fix, eslint --fix, ruff --fix, gofmt), and loop until the build is clean, the error signature stops changing, or the attempt cap is reached |
| `git_blame` | allow | Show per-line git blame for a workspace file, optionally limited to a line range |
| `git_branch` | ask | List, create, switch, rename, or delete git branches |
| `git_cherry_pick` | ask | Cherry-pick one or more commits onto the current branch; on conflicts the cherry-pick is aborted and the conflicted files are returned |
| `git_commit` | ask | Commit staged changes, optionally amending the last commit; generates a house-style message when omitted |
| `git_diff` | allow | Show a size-capped unified git diff, optionally scoped to a path or staged changes; structured returns files, hunks, and line counts as JSON |
| `git_log` | allow | Show the most recent git commits with hash, author, email, date, subject, body, and optional changed files |
| `git_merge` | ask | Merge a branch, abort a merge, or report merge conflicts |
| `git_pr` | ask | Create a pull request with the gh CLI when it is available |
| `git_rebase` | ask | Rebase onto a branch, continue, abort, or report rebase conflicts |
| `git_remote` | ask | List, add, remove, or rename git remotes |
| `git_reset` | ask | Reset commits or restore staged/working-tree paths |
| `git_stack` | ask | Manage a stack of dependent branches: create a branch from a parent, restack it onto an updated parent, submit the whole chain as pull requests, or list stacks |
| `git_stage` | ask | Stage or unstage files, or stage/unstage a single unified-diff hunk |
| `git_stash` | ask | List, push, pop, apply, drop, or clear git stashes |
| `git_status` | allow | Show structured git status entries for the current workspace |
| `git_sync` | ask | Fetch, pull, or push changes with a remote |
| `git_tag` | ask | List, create, or delete git tags |
| `git_worktree` | ask | List, create, or remove git worktrees |
| `glob` | allow | Find files matching a glob pattern relative to the working directory |
| `grep` | allow | Search files for a regular expression and return matching lines; binary files are reported as matching instead of dumping their bytes |
| `hotspots` | allow | Rank source files by churn times cyclomatic complexity from git history to find the riskiest hotspots |
| `http_request` | from config | Call an HTTP API: method, URL, query, headers, JSON/form/text body, secret-referenced auth, timeout and redirect control, with secret-redacted response output; run a saved request by name from .tippletree/http-requests/ with parameter overrides |
| `issue_assign` | from config | Assign a GitHub issue to a user |
| `issue_close` | from config | Close an issue on GitHub Issues or Linear |
| `issue_comment` | from config | Add a comment to an issue on GitHub Issues or Linear |
| `issue_create` | from config | Create a new issue on GitHub Issues or Linear |
| `issue_label` | from config | Add labels to a GitHub issue |
| `issue_list` | from config | List or search issues from GitHub Issues or Linear |
| `issue_show` | from config | Read one issue with its comments from GitHub Issues or Linear |
| `issue_triage` | from config | Triage open issues: suggest labels, duplicates, an assignee, and a plan; dry run unless apply is true |
| `kernel` | from config | Run snippets in long-lived python, node, or ruby interpreter sessions so variables and imports persist across calls, with timeouts, restart, and clean close |
| `lint` | allow | Run the project linter (cargo clippy, eslint, ruff, go vet, or a configured command) and return structured issues |
| `lsp` | allow | Query language server diagnostics, hover, definition, symbols, references, rename, or code actions for TypeScript, Python, Go, or Rust files |
| `notebook` | from config | Read Jupyter notebook (.ipynb) cells and their stored outputs, or execute code cells in order with python3 and write the captured outputs back |
| `package_add` | ask | Add a dependency with the project's package manager (cargo add, npm install, pnpm/yarn add, uv add, pip install plus requirements.txt), snapshotting the manifest and lockfile and rolling back on failure; needs confirm: true and an allowed permission prompt |
| `package_projects` | allow | Detect package manifests (Cargo.toml, package.json, pyproject.toml, requirements.txt), their package manager and lockfile, and list declared dependencies |
| `package_remove` | ask | Remove a dependency with the project's package manager (cargo remove, npm uninstall, pnpm/yarn remove, uv remove, pip uninstall plus requirements.txt), snapshotting the manifest and lockfile and rolling back on failure; needs confirm: true and an allowed permission prompt |
| `patch` | allow | Review and apply a unified diff atomically: every file is checked for conflicts first, and either all files change or none do |
| `plan` | allow | Create a dependency-ordered task plan and report which tasks are ready to start next |
| `pr_review` | ask | Round-trip a pull request review: read comments, optionally apply suggested fixes, reply in-thread, resolve threads, and re-request review |
| `probe_capabilities` | allow | Report a model's context window, tool-calling support, and image input support |
| `read` | allow | Read a file, optionally limited to a 1-based inclusive line range |
| `read_image` | from config | Read a local image file (png, jpeg, gif, webp) and attach it as an image content block |
| `repo_health` | allow | Summarise repository health: test files and cases, coverage report, dependency count and lockfile age, open issues, and git churn hotspots |
| `repo_map` | allow | Build a repository map that ranks source files by dependency centrality and lists each file's symbols, dependencies, and dependents |
| `runtime_detect` | allow | Detect installed language runtimes (nvm, pyenv, uv, rustup, mise), the versions the project requests (.nvmrc, package.json engines, .python-version, pyproject, rust-toolchain.toml, go.mod), which installed runtime satisfies each request, and the PATH that command tools should use |
| `rust_check` | allow | Run cargo check with JSON diagnostics and return structured Rust errors and warnings |
| `rust_fix` | ask | Run rustfmt and/or iterative cargo clippy --fix, then re-check diagnostics |
| `rust_lsp` | allow | Query rust-analyzer diagnostics, hover, definition, or document symbols |
| `rust_project` | allow | Detect Rust workspace root, packages, targets, and edition |
| `screenshot_compare` | from config | Compare two PNG screenshots pixel by pixel and report whether the fraction of differing pixels exceeds a threshold, optionally writing a diff PNG |
| `secret_scan` | allow | Scan staged changes, or given files and directories, for potential secrets before committing |
| `semantic_search` | allow | Search code by meaning with a local chunk index (embeddings when a local model is configured, otherwise a deterministic token and symbol ranking) |
| `shell` | from config | Run a shell command in the working directory; persistent mode keeps cwd, env, and shell state between calls |
| `snapshot` | allow | Create, list, restore, or delete workspace filesystem snapshots for rolling back risky changes |
| `sql` | from config | Run SQL against SQLite files (via python3's sqlite3), PostgreSQL (psql), or MySQL (mysql): query rows, list tables, describe schemas, or list indexes |
| `swarm_board` | from config | Shared task board for parallel agents: add a task, list tasks, claim one, complete it, release it, or read the next open task |
| `swarm_queue` | from config | FIFO merge queue for parallel agents: enqueue a finished branch, list the queue, read the next queued branch, or mark it merged, failed, or cancelled |
| `test_impact` | allow | Map changed workspace files to the tests likely to be affected, using test naming conventions and the file dependency graph |
| `test_run` | allow | Run the project's test runner (cargo test, vitest, jest, npm test, pytest, or go test) and return structured results with pass/fail counts and failing test names, files, lines, and messages |
| `todo` | allow | Replace the agent's structured task list with items that have id, content, status (pending, in_progress, completed), and optional blocked_by ids (alias depends_on); items are returned in dependency order with the ready and blocked tasks marked |
| `tool_output` | allow | Read, search, or list the full text of tool output that was compressed before reaching the model |
| `toolchain_bootstrap` | ask | Detect missing Rust, Node.js, Python, and Go toolchains and offer to install them with rustup, nvm, uv, or the Go tarball; returns a plan first and only runs installers with confirm: true and an approved permission prompt |
| `triage_failure` | allow | Classify a command or build failure into a category with likely causes and next steps |
| `web_fetch` | from config | Fetch an HTTP(S) URL and return readable text with HTML stripped and output size capped |
| `web_search` | ask | Search the public web and return structured results (title, url, snippet). Use web_fetch to read a result. |
| `write` | from config | Write content to a file, creating parent directories as needed |

# Swarm mode

Several agents can work the same repository at once when they share a task
board and a merge queue. The board says who is doing what; the queue is the
single lane where finished branches land, one at a time, so parallel work does
not collide on `main`.

Both live in the state directory under `swarm/` (`board.json` and `queue.json`)
and are shared by every agent and terminal on the machine. Set
`TIPPLE_SWARM_DIR` to keep a swarm in another folder.

## Task board

The board holds tasks with an id (`T-1`, `T-2`, …), title, description,
status (`open`, `claimed`, `blocked`, `done`), owner, branch, and notes.

- The `swarm_board` agent tool takes `action`: `add`, `list`, `get`, `claim`,
  `complete`, `release`, or `next`.
- `tipple swarm` exposes the same board:

```sh
tipple swarm add "port the config loader" --description "keep legacy keys" --owner alice
tipple swarm board
tipple swarm board --json
tipple swarm next
tipple swarm claim T-1 --owner bob
tipple swarm done T-1 --notes "tests green"
tipple swarm release T-1
```

Claiming an open task assigns it; claiming a task another agent already holds
is refused unless `--force` reassigns it. `next` returns the first open task so
a free agent can pick up work without coordinating by hand.

## Merge queue

Finished branches enter the queue in the order they were pushed, and are
merged one at a time.

- The `swarm_queue` agent tool takes `action`: `enqueue`, `list`, `next`,
  `complete`, `fail`, or `cancel`.
- The CLI drives the same queue and performs the git merges:

```sh
tipple swarm push agent/alice-parser --task T-1 --owner alice
tipple swarm queue
tipple swarm merge            # merge every queued branch in order
tipple swarm merge --once     # merge only the next queued branch
tipple swarm cancel Q-2
```

`tipple swarm merge` runs `git merge --no-ff --no-edit -- <branch>` in the current
checkout for the head of the queue; `push`/`enqueue` reject a branch name that
starts with `-` so it can never be read as a git option. A clean merge marks the item `merged` and,
when the item was queued with a `--task` id, marks that board task `done` with a
`merged <branch>` note; a conflict aborts the merge, records the error on the
item as `failed`, and stops
the run so the queue head stays visible instead of burying later branches.

## Queue status endpoint

`tipple dashboard serve` answers `GET /api/swarm/queue` (with the dashboard's
token, like its other `/api` routes) with the merge queue's current depth and
each item's state:

```json
{
  "depth": 2,
  "total": 3,
  "counts": {"queued": 2, "merged": 1, "failed": 0, "cancelled": 0},
  "items": [
    {"id": "Q-1", "branch": "agent/alice-parser", "task_id": "T-1",
     "owner": "alice", "status": "queued", "error": null,
     "enqueued_at_ms": 1767225600000, "updated_at_ms": 1767225600000}
  ]
}
```

`depth` counts the items still waiting to merge; `total` and `counts` cover
every item in the queue file, and `items` carries each branch with its
`queued`, `merged`, `failed`, or `cancelled` state, the task id and owner it
was pushed with, and the merge error when one was recorded.

The dashboard page reads the same endpoint for its **Merge queue** panel
(depth plus the per-item lines); when the queue file cannot be read the panel
says "Queue unavailable" and the rest of the dashboard still loads.

## Typical loop

1. An orchestrator (see [teams.md](teams.md)) or a person adds tasks to the
   board.
2. Each worker claims a task, works on its own branch, and completes the task.
3. The worker enqueues its branch with `tipple swarm push` (or the
   `swarm_queue` tool) and moves on to the next task.
4. Whoever integrates runs `tipple swarm merge` to land the queue in order.

# quire — CI state

What the CI code does today, as opposed to the target design in [`CI.md`](./CI.md). The server-side orchestration (run queue, bootstrap API, ingest, and the CI web views) was removed ahead of the re-architecture in [`plans/2026-08-12-ci-rearchitecture.md`](./plans/2026-08-12-ci-rearchitecture.md). Until that lands, CI runs only by hand.

## What runs

`quire-server` does not run CI. A push event triggers mirroring and nothing else.

`quire-ci` runs a pipeline locally against a workspace:

```sh
quire-ci -w <workspace> run --git-dir <git-dir> [--events null|stdout|<path>] [--out-dir <dir>]
```

`quire-ci` reads the commit SHA from `HEAD` in `--git-dir` and the ref from `git symbolic-ref HEAD`. A detached `HEAD` falls back to the ref `@`. `(sh …)` runs directly on the host, with no container.

`(secret …)` has no source in local runs, so every call fails with an unknown-secret error.

## Execution

`quire-ci` compiles `.quire/ci.fnl`, then runs jobs serially in topological order. It stops at the first job whose run-fn returns an error. Jobs downstream of that failure emit no events.

A compile error in `ci.fnl` emits `RunFinished { outcome: pipeline-failure }`, and `quire-ci` still exits 0.

## Event stream

`--events` writes one JSON object per line. The variants live in `quire-core/src/ci/event.rs`:

* `JobStarted { job_id }`
* `JobFinished { job_id, outcome: succeeded | failed }`
* `ShStarted { job_id, cmd }` / `ShFinished { job_id, exit_code }`
* `RunFinished { outcome: succeeded | pipeline-failure }`

Each `(sh …)` call writes a CRI-format log to `<out-dir>/jobs/<job>/sh-N.log`. Without `--out-dir`, `quire-ci` uses a tempdir and prints every log to stdout when the run ends.

## Database

Migrations still create the `runs`, `jobs`, and `sh` tables (see [`quire-server/migrations/`](../quire-server/migrations/)), but no code reads or writes them.

## Gaps

The following items from `CI.md` have no implementation:

| Gap | Notes |
| --- | --- |
| Server-triggered runs | Decided design in the re-architecture plan: a server-side run queue, and quire-ci in a per-run container over a Unix socket. |
| Job `skipped` outcome | Dependents of a failed job emit nothing. Tracked in ranger `wwpxzuvq` (Support skipped as a job outcome). |
| `:allow-failure` job flag | The structural validator doesn't recognize the key, and every job error is fatal. |

## Cross-references

* Architecture and rationale: [`CI.md`](./CI.md).
* Where the implementation is headed: [`plans/2026-08-12-ci-rearchitecture.md`](./plans/2026-08-12-ci-rearchitecture.md).
* Pipeline DSL: [`CI-FENNEL.md`](./CI-FENNEL.md).
* Code: `quire-ci/src/main.rs`, `quire-core/src/ci/`.

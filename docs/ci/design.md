# quire — CI design

How CI is meant to work in quire. [`state.md`](./state.md) describes what the
code does today; [`pipeline-dsl.md`](./pipeline-dsl.md) covers the
`.quire/ci.fnl` language.

> **Status:** target design, partly unsettled. The server doesn't run CI at all
> right now — pipelines run by hand with `quire-ci`, unsandboxed on the host.
> The run model below (queue, supersede, storage, job DAG) is decided. How a run
> *executes* is not: CI assumes Nix, and two shapes are on the table (see
> [Execution under Nix](#execution-under-nix)).

## Assumptions

* **The host runs NixOS.** Nix and the Nix daemon are available on the host.
  quire itself currently runs in a Docker container there, where Nix is not
  available. Either the container gets `/nix/store` and the daemon socket
  mounted in (and, for bwrap, user namespaces that Docker's default seccomp
  profile may block), or quire runs natively
  ([`ideas/run-quire-natively.md`](../ideas/run-quire-natively.md)). Which one
  is open.
* **A repo that uses CI has a `flake.nix`.** The flake, pinned by `flake.lock`,
  is where the toolchain comes from. There are no Docker images, no
  `.quire/Dockerfile`, and no `(ci.image …)` declaration.

These replace the Docker-based design (per-run containers, docker-out-of-docker,
a static musl `quire-ci` bind-mounted into arbitrary images). Under either
execution shape that machinery has nothing left to do.

## Shape

The runner lives **in-process with `quire serve`**, as a long-lived tokio task.
It doesn't get its own process because it doesn't execute user code in its
address space: it picks runs off a queue, materializes a workspace, hands
execution to a sandboxed child, and records what comes back.

```text
quire serve (one process)
  ├── HTTP server
  ├── event listener   ← push events from the post-receive hook
  └── runner task      → one sandboxed child per run
```

Per-run, not long-lived runners. A pool of warm runners amortizes startup at the
cost of hermeticity — run N+1 inherits whatever run N left behind, which becomes
a permanent class of "fails after the previous run" debugging. Under Nix the
toolchain cache is the store, so warm runners buy even less than they would with
Docker.

## Communication: SQLite as state of record

Run records in SQLite are the **durable truth** once written. The hook is a thin
transport: it sends a push event over a Unix socket to `quire serve`, which is
the sole writer of run records.

| Component                   | Reads from       | Writes to                | In-memory comms              |
| --------------------------- | ---------------- | ------------------------ | ---------------------------- |
| Hook (`post-receive`)       | —                | —                        | push event → listener socket |
| Listener (in `quire serve`) | —                | `runs` rows              | wakeup → runner (`Notify`)   |
| Runner (in `quire serve`)   | SQLite           | SQLite, workspaces, logs | broadcast logs → web         |
| Web (`quire serve`)         | SQLite on demand | —                        | subscribe to log broadcasts  |

The listener binds `/var/quire/server.sock`, parses incoming events, replaces
any queued or running run for the same `(repo, ref)`, inserts the new run row,
and fires a `Notify`. The wakeup carries no payload — the runner queries SQLite
for the next pending run, so missed or duplicated wakes are idempotent.

**Zero-loss-on-server-down is not provided.** If `quire serve` is down at push
time, the hook's connect fails, the pusher sees a warning, and no run is
created. The push itself is still accepted. The mitigation is running
`quire serve` under a supervisor; a hook fallback that writes SQLite directly is
deferred until it bites.

## The queue

The database is already shaped for a queue: `runs_pending` indexes
`created_at WHERE outcome IS NULL`. A runner task waits on the `Notify` and
selects the next pending run. Concurrency is a semaphore, not a structural
accident.

On startup, quire reconciles orphans. A run that was queued but never dispatched
goes back in the queue; only `dispatched_at IS NOT NULL AND resolved_at IS NULL`
is a genuine orphan and gets resolved as failed. (The server code removed in
November resolved every unfinished run, which a real queue makes a bug.)

## Concurrency: max one run at a time

**One run executes at a time across the forge.** Job 2 of repo A waits for job 1
of repo B.

* Cache contention disappears — no two runs touch the same cache simultaneously.
* Resource limits are trivial: the box is dedicated to whatever's running.
* Queueing is FIFO. No fairness story needed.

The cost is latency under load, which at personal scale is almost never felt.
The escape valve is a `max_concurrent_runs` knob on the semaphore; the queue,
supersede logic, and schema don't change.

## Supersede semantics

When a new push arrives for a `(repo, ref)` that already has work queued or
running:

* **Queued, not yet started:** the new push replaces it.
* **Running:** kill the run's sandboxed child, then enqueue the new run.
* **Different ref of the same repo:** unaffected.

The outcome is currently spelled `superseded`. It is being renamed to
`replaced`, which says what happened and leaves `canceled` free for
operator-initiated cancellation (ranger `sxxrppsm`). The same migration adds a
nullable `replaced_by` column so a dead-end run page can say "replaced by run
abc123."

## The job DAG

Jobs form a dependency graph. Under the Fennel shape it comes from each job's
inputs list ([`pipeline-dsl.md`](./pipeline-dsl.md)); under the checks shape
it's the derivation graph.

* Dependencies are needs-all: a job runs only when *all* its inputs succeed.
* Cycles are rejected at registration (Kahn's algorithm), with an error that
  names the cycle.
* A failed job marks its transitive dependents `skipped`. Today the executor
  stops at the first failure and dependents record nothing (ranger `wwpxzuvq`).
* `:allow-failure` — "lint can fail and we still deploy" without dropping the
  ordering edge — is designed but not implemented.

Jobs run serially in topological order under max-concurrency 1. Lifting that
changes the executor, not the spec.

## Execution under Nix

Two shapes. Neither is decided.

### Shape A: flake as environment

`ci.fnl` stays the pipeline. `quire-ci` evaluates it and runs each `(sh …)`
inside the repo's devShell environment. The runner realizes the devShell, then
starts `quire-ci` under bubblewrap with the store mounted read-only:

```sh
bwrap --ro-bind /nix/store /nix/store --bind <workspace> /work --chdir /work \
      --proc /proc --dev /dev --tmpfs /tmp --unshare-pid --die-with-parent \
      quire-ci run …
```

This is the "OCI + bubblewrap" path the Docker-era design deferred, minus
everything that made it expensive. A Nix closure needs no writable rootfs
overlay, no image refresh story, and no OCI config parsing.

`quire-ci` is a direct child of the runner, so it can inherit one end of a
socketpair as its event channel: JSON Lines in both directions,
`quire_core::ci::event::Event` up, a small command enum (bootstrap, secret
responses, cancel) down. No socket file, no auth, and `waitpid` plus EOF is an
authoritative termination signal.

Pros:

* Keeps the Fennel DSL — matrix builds, helpers, and conditionals as real code.
* Repos only need a devShell, which most already have.
* Network access works the way tests expect (`cargo fetch`, `npm install`).
* Checks and side effects use one mechanism.

Cons:

* quire owns the sandbox: the bwrap argv, resource limits
  (`systemd-run --scope`), and network policy.
* quire owns caching: `target/`, cargo registry, and npm caches still need
  bind-mounted directories.
* quire owns the DAG scheduler, logs, and the watchdog.
* Third-party code from dependencies runs with network access in a sandbox quire
  built. Secrets have to be gated some other way.

### Shape B: checks and effects

The flake's `checks.<system>.*` are the jobs, built by the Nix daemon.
Side-effecting work — releases, deploys, anything that needs a secret — is a
separate class of *effects* that run outside the Nix sandbox, only on trusted
refs, only after checks pass. Hercules CI and buildbot-nix work roughly this
way.

Pros:

* The Nix build sandbox has no network (except hash-checked fixed-output
  fetches), no secrets, and no host filesystem. Untrusted refs are safe to
  build.
* The derivation graph is the DAG; `--keep-going` reports dependents of a failed
  build as dependency failures.
* The store is the cache. Timeouts are `--timeout` and `--max-silent-time`.
* `nix build --log-format internal-json` emits structured start/stop/log events
  per derivation, which covers most of an event stream.
* Much of `quire-ci` and the transport may not be needed for checks at all.

Cons:

* Every repo packages its checks as derivations (crane for Rust). Tests that
  need the network or Docker don't fit and must move to effects or go.
* Builders that pin a fixed-output hash (`buildNpmPackage`, `buildGoModule`,
  bundix) break on every lockfile bump until the hash is regenerated.
  Lockfile-reading builders (crane, `importNpmLock`) don't.
* The flake is evaluated on the host. Evaluation is pure, but it can exhaust
  memory, and a bumped input means evaluating code nobody reviewed.
* The effects mechanism still needs designing — whether it's `ci.fnl`, a flake
  output, or something else.
* quire's run/job/sh model has to map onto derivations and their logs.

A hybrid is possible: checks through Nix, effects through `ci.fnl` on trusted
refs.

### Constraints either shape has to meet

* **Dependencies are third-party code.** `ci.fnl` is written by the operator,
  but every `build.rs`, proc macro, and postinstall script is not, and an
  automated updater ([`ideas/renovate.md`](../ideas/renovate.md)) makes that
  routine. Secrets must not be reachable from code that builds an unreviewed
  dependency bump.
* **Nix is configured defensively.** The user CI builds as is not in
  `trusted-users`, `accept-flake-config` stays off, and sandboxing stays on.
  Otherwise a flake can set its own substituters or options.
* **Local runs reproduce the server.** `flake.lock` pins the toolchain, so
  `nix develop -c quire-ci run` (A) or `nix flake check` (B) should match the
  server minus isolation. bwrap is Linux-only; a Mac gets native runs only.

## Run lifecycle

1. **`post-receive`** sends a push event
   (`{type, repo, pushed_at, refs: [{ref, old_sha, new_sha}, ...]}`) over
   `/var/quire/server.sock` and exits. No CI work runs in the hook.
2. **The listener** replaces existing work for each `(repo, ref)`, inserts a run
   row per ref, and fires the `Notify`.
3. **The runner** selects the next pending run and stamps `dispatched_at`.
4. **Materialize the workspace.**
   `git --git-dir=repos/foo.git archive <sha> | tar -x -C workspace/`. No
   worktree, no checkout state on the bare repo.
5. **Execute** under the chosen shape, projecting events onto the `jobs` and
   `sh` tables as they arrive.
6. **Resolve.** Stamp `resolved_at` and an `outcome` (`succeeded` or a
   `failed-*` value). Delete the workspace.

## Run record schema

```text
quire.db
  runs table: id, repo, ref_name, sha, pushed_at_ms, created_at,
              dispatched_at, resolved_at, outcome, run_token, traceparent
  jobs table: run_id, job_id, state, exit_code, started_at_ms, finished_at_ms
  sh table:   run_id, job_id, started_at_ms, finished_at_ms, exit_code, cmd

runs/<repo>/<run-id>/
  workspace/               # materialized checkout, deleted at resolve
  jobs/<job-id>/sh-<n>.log # one CRI-format log per (sh ...) call
```

The tables exist today but nothing reads or writes them. `run_token` belonged to
the removed HTTP transport.

Logs use [k8s CRI log format][cri]: each line is
`<RFC3339 ts> <stream> F <content>`. One file per `(sh ...)` call keeps writes
append-only and lets the web UI stream a single command's output. Under shape B
the unit is a derivation's build log instead.

[cri]: https://github.com/kubernetes/cri-api

## Fennel evaluation

`.quire/ci.fnl` is **executed**, not parsed: matrix builds, helpers, and
conditionals fall out of real code. Eval happens once at run start, and the DAG
is static after it returns.

The execute VM is to be hardened — `Lua::new()` with `io`/`os`/`debug` removed,
exposing only `{sh, secret, jobs, string, table, math}` — so `(sh …)` is the one
chokepoint for host effects (ranger `lsqluktu`, with `rzsonvsx` layering Luau on
top). That matters most under shape A, where `ci.fnl` drives everything. Under
shape B its role shrinks to effects, or disappears.

## Open questions

* **Shape A, B, or a hybrid.** See above.
* **What effects are wanted.** None run through quire CI today: mirroring is
  server-side and releases run on GitHub Actions. If the honest answer is "none
  yet," checks alone may be enough for now.
* **How trust is assigned.** Branch names are spoofable by anyone who can push;
  the SSH key that pushed is not. Whether trust follows the pusher, the ref, or
  both is open.
* **Updater integration.** Renovate can't talk to quire directly; see
  [`ideas/renovate.md`](../ideas/renovate.md).
* **Watchdog timeout.** Long enough for a slow first build, short enough that a
  wedged run doesn't strand the queue.
* **Secrets.** How effects (or jobs, under A) receive them, and from where.
* **Services and sidecars.** Jobs that want postgres or redis alongside. Not v1.
* **Pipeline error UX.** Compile errors should start a run that fails
  immediately rather than fail the push — hooks stay fast and CI errors belong
  in CI history.
* **Store GC.** Which gcroots CI holds, and for how long.

## Decided

* **Runner is in-process** with `quire serve` as a tokio task.
* **SQLite is the primary store** for run and job state; migrations are embedded
  and append-only.
* **Hook is a transport, not a writer.** Zero-loss-on-server-down is dropped.
* **Nix supplies the environment.** No Docker images, no `.quire/Dockerfile`, no
  `(ci.image …)`.
* **Per-run sandboxing**, not long-lived runners.
* **Workspace materialized via `git archive`**, not a worktree.
* **Max concurrency 1** across the forge, as a semaphore over a real queue.
* **Jobs are a needs-all DAG**, scheduled serially in topological order.
* **Replace on same `(repo, ref)`**: replace queued, kill running.
* **Mirroring is not a CI concern.** It's server-side; see
  [`architecture.md`](../architecture.md).

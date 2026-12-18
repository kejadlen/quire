# quire docs

Living documents. Keep them true as behavior changes; `AGENTS.md` lists
which to check.

| Doc | Covers |
| --- | --- |
| [`architecture.md`](./architecture.md) | System shape, host/container split, access model, locked-in decisions, open questions. |
| [`config.md`](./config.md) | Global and per-repo config schemas, secrets, redaction. |
| [`fennel.md`](./fennel.md) | How `.fnl` files are loaded into typed Rust structs. |
| [`style-guide.md`](./style-guide.md) | Product personality, vocabulary, typography, color, web UI components. |
| [`ci/design.md`](./ci/design.md) | CI target design: queue, supersede, storage, and the open choice of how runs execute under Nix. |
| [`ci/state.md`](./ci/state.md) | What the CI code does **today**, and the gaps against the design. |
| [`ci/pipeline-dsl.md`](./ci/pipeline-dsl.md) | The `.quire/ci.fnl` pipeline DSL: `(job id inputs run)`, sources, runtime primitives. |
| [`host/`](./host/README.md) | Reference host configs: sshd block and container start. |

## Ideas

[`ideas/`](./ideas/README.md) holds directions nobody has committed to yet —
what each would simplify and cost. Adopted ideas move into the docs above.

## History

Dated plans and notes used to live in `docs/plans/` and `docs/notes/`. They
were deleted once their still-relevant decisions were folded into the docs
above. Ranger tasks and old commit messages still cite them; read one from
history:

```sh
jj file list -r a74cf919d docs/plans docs/notes
jj file show -r a74cf919d docs/plans/2026-08-12-ci-rearchitecture.md
```

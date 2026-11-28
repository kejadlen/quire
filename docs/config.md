# Config files

Quire reads a Fennel config file at `/var/quire/config.fnl` on the
bind-mounted volume. It is pure data — a single top-level table —
loaded via the embedding described in [`fennel.md`](fennel.md).

## Global config

Lives at `/var/quire/config.fnl` on the bind-mounted volume.
Operator-created. Read once at launch; a server restart is required to
pick up changes.

| Key                       | Type           | Required | Purpose                                                  |
|---------------------------|----------------|----------|----------------------------------------------------------|
| `:port`                   | integer        | no       | TCP port the HTTP server binds to (on `0.0.0.0`). Default: `3000`. |
| `:host`                   | string         | no       | Hostname used in the clone URL shown in the repo sidebar, e.g. `"quire.local"` renders `https://quire.local/{repo}.git`. |
| `:sentry :dsn`            | `SecretString` | no       | Sentry DSN for error reporting from `quire`. Omit to disable. |
| `:secrets`                | table          | no       | Named secrets referenced by per-repo mirror targets. Not exposed to `ci.fnl` jobs until the server runs CI again. |

Note: multi-word key names use hyphens, not underscores (kebab-case).

Mirror push tokens live in `:secrets`. Each per-repo mirror target names
the secret holding its token (see [Per-repo config](#per-repo-config)).

## Tracing

Sentry receives errors only, not performance traces. Traces from `quire` and
`quire-ci` are exported over OTLP/HTTP, configured by the standard
OpenTelemetry environment variables rather than the config file. Set
`OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` (the full URL) or
`OTEL_EXPORTER_OTLP_ENDPOINT` (the base URL) to enable export; `quire-ci`
inherits it from `quire`. TLS trusts the system certificate store.

`QUIRE_LOG` sets what is written to stderr, as a `tracing` filter; unset, only
errors are logged. It does not affect traces or Sentry, which see spans and
events at `info` and above. The one exception: Sentry ignores the TLS
certificate verifier's own log lines, because the failed request is reported too.

An event raised inside a span carries that span's OpenTelemetry trace id, and
`quire-ci` continues the trace of the server run that started it.

Minimal (no Sentry, no secrets):

```fennel
{}
```

With Sentry and mirror tokens sourced from Docker secrets:

```fennel
{:sentry {:dsn "https://key@o0.ingest.sentry.io/0"}
 :secrets {:github-mirror {:file "/run/secrets/github_token"}
           :gitea-mirror {:file "/run/secrets/gitea_token"}}}
```

A missing file causes all settings to use their defaults. A malformed
file surfaces as a Fennel parse or eval error at startup and prevents
the server from starting.

## Per-repo config

Files quire reads from a checked-in `.quire/` directory in the working
tree:

- `.quire/ci.fnl` — pipeline definition (jobs, image).
- `.quire/Dockerfile` — will supply the per-run container image once CI
  runs in containers (see `plans/2026-08-12-ci-rearchitecture.md`); not
  consumed yet.
- `.quire/config.fnl` — per-repo settings; read at the pushed commit's
  SHA on every push.

### `.quire/config.fnl` schema

| Key             | Type  | Required | Purpose                                                        |
|-----------------|-------|----------|----------------------------------------------------------------|
| `:mirrors`      | table | no       | Remotes to push every updated ref to, keyed by HTTPS URL. Each value names the global `:secrets` entry holding that remote's push token. Non-fast-forward updates are rejected, not forced. Empty or absent disables mirroring. |

Each remote authenticates with HTTP Basic `token:x-oauth-basic`, which
GitHub and Gitea both accept for a personal access token. A remote whose
secret names no global secret fails that push and is reported; other
remotes still run.

Example mirroring to both GitHub and Gitea:

```fennel
{:mirrors {"https://github.com/user/repo.git" :github-mirror
           "https://gitea.example/user/repo.git" :gitea-mirror}}
```

The file is read via `git show <new-sha>:.quire/config.fnl`, so changes
take effect on the push that includes the commit updating the file.

## SecretString values

Any field typed as `SecretString` accepts two shapes:

- A plain string: `"hunter2"`.
- A file reference: `{:file "/run/secrets/github_token"}`.

File references are resolved on first call to `.reveal()` and cached
for the lifetime of the parsed value. A single trailing newline is
stripped (Docker secrets convention); additional trailing newlines are
preserved.

The `Debug` impl redacts the value, so a config struct slipping into a
`tracing::debug!` call won't leak the secret. Calling `.reveal()` and
logging the result bypasses this — don't.

## Secret redaction in CI output

Resolved secret values are scrubbed from CI output before persistence.
When a job calls `(secret :name)`, the returned value is registered
for the run; later appearances in `(sh ...)` stdout, stderr, or
recorded command strings are replaced with `{{ name }}` in:

- The CRI log files written under each run's workspace.
- The `sh.cmd` column.
- Any other `ShOutput`-derived persistence.

Limits worth knowing:

- Values shorter than 8 bytes are not registered. Common short
  strings like `"true"` or `"yes"` would otherwise produce
  unacceptable false-positive replacements. A `WARN`-level trace
  event is emitted when a short value is skipped, so an operator
  can see why a particular token is showing up unredacted.
- Encoded forms (base64, URL-encoded, hex) are not registered. A
  job that emits the secret in a transformed form is on its own.
- The value returned by `(secret :name)` to the Lua caller is the
  raw secret; subsequent `(sh ...)` calls composed from it have
  their *recorded* output redacted at record time.
- Tracing output is not yet redacted (tracked separately).

## See also

- [`fennel.md`](fennel.md) — how Fennel files are loaded into Rust structs.
- `quire-server/src/quire/mod.rs` — `GlobalConfig` and `RepoConfig` definitions.
- `quire-core/src/secret.rs` — `SecretString` implementation and tests.

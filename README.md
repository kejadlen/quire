# quire

A personal source forge. Single-user, self-hosted, minimal.

Named after the old bookbinding term: a gathering of folded leaves, sewn
together. Your repos are quires; the whole thing is a quire of quires.

## What it is

A Rust binary that runs in a Docker container, fronted by the host's sshd and a
TLS-terminating reverse proxy. It gives you:

- **Git hosting over SSH**, via the host's sshd dispatching into the container.
  Explicit repo creation (`ssh git@host quire repo new <name>`).
- **A read-only web view** for browsing README, tree, history, blame, diffs, and
  refs. Files support line permalinks: `#L42` for a single line, `#L10-L20` for
  a range. Selecting lines also adds a `?lines=` query (`?lines=10-20#L10-L20`)
  so the server can see the range. Pages carry Open Graph tags, so links pasted
  into Slack or Discord unfurl with a title and summary, and a line-range link
  shows the selected code as the preview.
- **Fennel-based CI** (Fennel is a Lisp that compiles to Lua), with pipelines
  defined in `.quire/ci.fnl`. Unsandboxed since every pipeline is code I've
  written; a sandboxed opt-in is planned for the day quire ever runs code I
  haven't.
- **Automatic mirroring** to GitHub, Gitea, or any HTTPS remote on every push.
  Map each remote URL to a push token in `.quire/config.fnl` under `:mirrors`
  (the value names an entry in the global `:secrets`); quire pushes every
  updated ref to all of them independently of CI.
- **Email notifications** (planned) for CI failures and recoveries. SMTP via
  `msmtp`; plain text; per-repo config for what to send and to whom.

No issues, no PRs, no user management, no webhooks. Use the GitHub mirror for
the social stuff; quire is your forge.

Post-v1, the feature I most want to build is a richer line/file history view —
blame ladder, range-follow, rename trails — the thing every forge does poorly.

## Creating a repository

Quire requires explicit repository creation — repos are not created
automatically on first push.

Create the bare repo on the server:

```sh
ssh git@host quire repo new foo.git
```

Names must end in `.git`. One level of grouping is supported: `work/foo.git` is
valid, `a/b/c.git` is not.

Then add the remote and push:

```sh
jj git remote add origin git@host:foo.git
jj git push
```

Other management commands: `quire repo list`, `quire repo rm foo.git`, and
`quire mirror push foo.git refs/heads/main` (re-trigger mirroring of a ref),
invoked the same way via SSH.

To retire a repo without deleting it, run `quire repo archive foo.git`. An
archived repo rejects pushes and skips CI and mirroring, but can still be cloned
and fetched. The web UI tags its pages "archived" next to the repo name and
lists it in a separate section at the bottom of the home page, and
`quire repo list` marks it `(archived)`. For structured output,
`quire repo list --json` prints an array of `{"name": ..., "archived": ...}`
objects. `quire repo unarchive foo.git` reverses it.

## Design principles

Quire holds to a few principles:

- **The container is pure quire.** SSH auth and TLS/web auth both live on the
  host (host sshd, reverse proxy). The container runs `quire`, git, and msmtp.
  One job per surface.
- **Don't own ssh.** The host's sshd handles auth, channels, and key management;
  `ForceCommand` dispatches authenticated invocations into the container via
  `docker exec`. Quire's integration point is git hooks and the `quire exec`
  dispatch target.
- **Web auth at the reverse proxy.** The proxy (Caddy or equivalent) handles
  authentication and injects a trusted identity header. Quire reads the header
  and applies per-repo visibility: public repos are world-readable, private
  repos and CI logs require auth. Any auth mechanism the proxy supports (basic,
  OAuth, SSO) Just Works — quire stays scheme-agnostic.
- **Git's filesystem is the source of truth for repos.** Bare repos under
  `/var/quire/repos/` are the primary artifact. CI run and job state lives in
  SQLite at `/var/quire/quire.db`; the filesystem holds per-run workspaces and
  logs only.
- **Built for jj.** The primary client is Jujutsu, which means routine
  force-pushes, short-lived refs, and unstable SHAs. No git-flow-shaped
  assumptions in the UI or CI.
- **Push should fail fast, loudly, and correctly.** No silent drift between
  quire and GitHub. No accepted-but-unreplicated state.
- **Config is code.** Global config is Fennel. CI pipelines are Fennel. If
  you're going to have a scripting language, have one.

## Layout

Quire's data lives under one volume:

```text
/var/quire/
  quire.db         SQLite database: CI run, job, and sh state
  repos/           bare git repos; per-repo config lives in-tree at .quire/config.fnl
  runs/            per-run workspaces and CI logs
  config.fnl       global config; see docs/config.md for the schema
```

Host-side config (sshd_config block, Caddyfile, docker-compose file) lives on
the host, version-controlled separately. See `docs/host/` for reference configs,
`docs/architecture.md` for the overall shape, and `docs/config.md` for the
global and per-repo Fennel schemas.

## Status

Early development. SSH dispatch, repo management, server-side mirroring, the web
view, and the Fennel CI MVP work; CI currently runs pipelines by hand as an
unsandboxed host subprocess — server-run CI under Nix is next (see
`docs/ci/design.md`) — and email notifications are still ahead. See
`docs/architecture.md` for the design and open questions.

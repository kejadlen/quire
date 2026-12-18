# Renovate

Run [Renovate][renovate] to keep dependencies current across repos hosted on
quire. Unsettled: how it reaches quire, whether it automerges, and what that
means for CI trust.

[renovate]: https://docs.renovatebot.com/

## Renovate can't talk to quire

Renovate works through a forge API. Supported platforms are GitHub, GitLab,
Gitea, Forgejo, Bitbucket, and Azure DevOps, plus a few experimental ones.
Its `local` platform is for dry runs only — "Branch creation is not
supported" ([docs][local]). Quire isn't a platform, so something has to give:

[local]: https://docs.renovatebot.com/modules/platform/local/

* **Against the GitHub mirror.** Renovate opens PRs on GitHub; GitHub
  Actions tests them. You merge locally and push to quire; the mirror push
  marks the PR merged. Untrusted code never runs on quire's host before
  review. The cost is that GitHub becomes part of the update workflow, not
  just a replica.
* **Quire implements enough of the Gitea/Forgejo API.** PRs, statuses,
  branches, comments. A large surface for a forge whose
  [`architecture.md`](../architecture.md) rules out PRs.
* **Skip Renovate on quire.** A scheduled job runs `nix flake update` and
  `cargo update` and pushes an `update/*` branch. Cheap, but loses
  Renovate's grouping, changelogs, and ecosystem coverage.

## Trust

Every dependency is third-party code — a hand-run `cargo add` already pulls
in someone else's `build.rs`. Renovate doesn't create that problem; it makes
it frequent and unreviewed. Whatever CI shape lands
([`ci/design.md`](../ci/design.md)) has to keep secrets away from builds of
unreviewed bumps.

* **Who pushed matters more than the branch name.** If Renovate pushes to
  quire with its own SSH key, quire knows which pushes came from it.
* **Automerge collapses the boundary.** A bump that automerges reaches
  `main` unreviewed, and the next secret-bearing step runs it. No CI design
  fixes that. The levers are reviewing merges, or Renovate's
  `minimumReleaseAge` so new releases age before adoption.

## Renovate and Nix

* The [Nix manager][nix] is beta and opt-in (`"nix": {"enabled": true}`).
  It updates `flake.lock` inputs from git refs and runs Nix itself, so
  wherever Renovate runs needs Nix installed.
* Language-lockfile bumps collide with Nix builders that pin a fixed-output
  hash. The check fails on every bump until the hash is regenerated:

| Ecosystem | Builder                  | Survives a Renovate bump?                                        |
| --------- | ------------------------ | ---------------------------------------------------------------- |
| Rust      | crane, `importCargoLock` | Yes — reads `Cargo.lock` directly                                |
| npm       | `buildNpmPackage`        | No — `npmDepsHash`. `importNpmLock` reads the lockfile directly. |
| Ruby      | `bundlerEnv` + bundix    | No — `gemset.nix` needs regenerating                             |
| Go        | `buildGoModule`          | No — `vendorHash`                                                |

* Self-hosted Renovate can run `postUpgradeTasks` (allowlisted commands) to
  regenerate hashes after a bump.
* If quire runs natively ([`run-quire-natively.md`](./run-quire-natively.md)),
  deploying quire is a flake-input bump on the host — which Renovate's Nix
  manager can open too.

[nix]: https://docs.renovatebot.com/modules/manager/nix/

## Open questions

* Which of the three routes above?
* Automerge on green, or merge every bump by hand?
* Which repos — quire alone, or the Ruby and npm projects too? The hash
  table above matters much more for the latter.

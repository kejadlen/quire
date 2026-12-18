# Run quire natively on NixOS

quire's host runs NixOS, but quire itself runs in a Docker container. Running
it directly — packaged by quire's flake and configured by a NixOS module from
the same flake — removes most of the deployment machinery.

## What goes away

| Today | Natively |
| --- | --- |
| `Dockerfile`: a stage compiling git 2.54 from source (Debian trixie ships 2.47), cargo-chef, a musl stage, a `docker:cli` copy, a runtime stage | A Nix package. nixpkgs already ships a new enough git. |
| `ForceCommand docker exec --interactive quire-container quire exec …` | `ForceCommand <store path>/bin/quire exec "$SSH_ORIGINAL_COMMAND"`. The `docker exec` latency question in `architecture.md` goes with it. |
| `--user $(id -u git)`, `HOME=/tmp`, the dubious-ownership workaround, `--group-add docker` | quire runs as a real `git` user with a real home. |
| `/var/run/docker.sock` mounted into the container | Gone. The socket is root-equivalent and, with server-side CI removed, unused. |
| Release job: buildx, GHCR push, GHA layer cache | Deploys bump the quire flake input on the host and `nixos-rebuild`. |
| Most of [`host/`](../host/README.md) and the "all-in-one image" section of `architecture.md` | Module options. |

It also simplifies CI: no docker-out-of-docker path pinning, and the runner
can spawn sandboxed children directly and hand them file descriptors. See
[`ci/design.md`](../ci/design.md).

## Shape

quire's `flake.nix` gains:

* `packages.default` — `quire` and `quire-ci`, built with crane or
  `rustPlatform.buildRustPackage`.
* `nixosModules.default` — everything `host/README.md` currently does by hand.

The host's config imports the module and sets options:

```nix
services.quire = {
  enable = true;
  dataDir = "/var/quire";
  secrets.github-mirror = "/run/agenix/github-token"; # → LoadCredential
};
```

The module owns:

| Piece | Replaces |
| --- | --- |
| A `git` system user and a tmpfiles rule for `/var/quire` | Host README steps 1–2 and the uid workarounds |
| A `quire serve` systemd unit, hardened (`ProtectSystem=strict`, `ReadWritePaths`, `NoNewPrivileges`, `PrivateTmp`) | `docker run`, the volume, `--user`, `HOME=/tmp` |
| A `services.openssh` `Match User git` block | `host/sshd_config` |
| `programs.git.config` setting `hook.quire.*` | `git config --system` in the Dockerfile |
| `LoadCredential=` for secrets | `/run/secrets` mounts. `SecretString`'s file resolver works unchanged. |
| Optionally, a Caddy vhost | The reverse-proxy part of the host README |

The module lives in quire's flake, not the host's config repo. Its options
track quire's config schema, so they should change in the same commit as the
code.

## Gotchas found so far

* **Version stamping.** Both `build.rs` files (`quire-server/build.rs`,
  `quire-ci/build.rs`) shell out to `jj log` and `date` when `QUIRE_VERSION`
  is unset. The Nix sandbox has neither `jj` nor `.jj`, so the version comes
  out `unknown`. Set `QUIRE_VERSION` from `self.lastModifiedDate` and
  `self.shortRev` in the derivation.
* **PATH lookups.** `dispatch_quire` runs `Command::new("quire")`
  (`quire-server/src/bin/quire/commands/exec.rs`), the hook command is
  `quire hook post-receive`, and dispatch runs `git` — all by name. Under
  sshd's `ForceCommand`, PATH is the `git` user's login environment. Either
  the module sets PATH, or the code execs `std::env::current_exe()` and the
  hook config uses an absolute store path.
* **Tests in `checkPhase`** need `git` in `nativeBuildInputs`. This is also
  a first look at whether quire's tests fit in the Nix build sandbox, which
  matters for CI shape B.
* **Native dependencies.** `rusqlite` (bundled) and `mlua` (vendored
  `lua-src`) should build as-is. `aws-lc-sys` may want `cmake` depending on
  version.
* **SIGTERM** handling stays — systemd sends it too. Only the PID 1 comment
  in `server.rs` changes.

## What's lost

* **Filesystem confinement for the SSH path.** systemd hardening confines
  `quire serve`, but `quire exec` runs under sshd as `git`, outside the
  unit. The exec allowlist is the real boundary either way, as
  `architecture.md` already says.
* **"docker run this"** for anyone else. `architecture.md` already says
  that isn't a goal.
* **Rollback by image tag.** It becomes a NixOS generation rollback.

## First step

`packages.default`. Nothing else works until the flake can build quire, and
building it surfaces the gotchas above.

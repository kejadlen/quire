# Ideas

Directions worth keeping that nobody has committed to. An idea doc records
the thinking so far: what it would simplify, what it would cost, and what's
still unresolved.

Ideas aren't the design. When one is adopted, fold what still holds into the
living docs ([`architecture.md`](../architecture.md), [`ci/`](../ci/), and the
rest), file the work in ranger, and delete the idea doc. When one is
rejected, delete it, or add a line saying why so it doesn't get re-proposed.

| Idea | Summary |
| --- | --- |
| [`run-quire-natively.md`](./run-quire-natively.md) | Drop the container; ship quire as a NixOS module from its own flake. |
| [`renovate.md`](./renovate.md) | Automated dependency updates, and how they interact with Nix and CI trust. |
| [`https-clone.md`](./https-clone.md) | Read-only clone over smart HTTP via `git http-backend`. |

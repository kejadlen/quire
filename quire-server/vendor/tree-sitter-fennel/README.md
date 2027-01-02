# tree-sitter-fennel

Generated parser for Fennel, vendored because the grammar isn't on crates.io.
`build.rs` compiles it.

- Source: <https://github.com/TravonteD/tree-sitter-fennel>
- Commit: `36eb796a84b4f57bdf159d0a99267260d4960c89`
- License: MIT (`LICENSE`, copied unmodified)

To update, copy `LICENSE`, `src/parser.c`, and `src/tree_sitter/parser.h` from
upstream and change the commit above. The highlight query is quire's own, in
`quire-server/queries/fennel.scm`.

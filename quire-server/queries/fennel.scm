; The whole highlight query: vendor/tree-sitter-fennel doesn't have one.

(comment) @comment
(string) @string
(escape_sequence) @escape

[
  (boolean)
  (nil)
  (number)
] @constant

[
  "("
  ")"
  "["
  "]"
  "{"
  "}"
] @punctuation

(fn name: (_) @definition)
(lambda name: (_) @definition)
(program (global (binding) @definition))
(program (local (binding) @definition))
(program (var (binding) @definition))

; The whole highlight query: the crate doesn't export one.

(comment) @comment
(heredoc_template) @string

[
  (quoted_template_start)
  (quoted_template_end)
  (template_literal)
] @string

[
  (bool_lit)
  (null_lit)
  (numeric_lit)
] @constant

[
  "("
  ")"
  "["
  "]"
  "{"
  "}"
  (template_interpolation_start)
  (template_interpolation_end)
] @punctuation

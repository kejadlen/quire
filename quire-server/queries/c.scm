(function_definition
  declarator: (function_declarator
    declarator: (identifier) @definition))

; Returns a pointer.
(function_definition
  declarator: (pointer_declarator
    declarator: (function_declarator
      declarator: (identifier) @definition)))

(struct_specifier name: (type_identifier) @definition body: (_))
(union_specifier name: (type_identifier) @definition body: (_))
(enum_specifier name: (type_identifier) @definition body: (_))
(type_definition declarator: (type_identifier) @definition)
(preproc_def name: (identifier) @definition)
(preproc_function_def name: (identifier) @definition)

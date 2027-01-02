(function_definition
  declarator: (function_declarator
    declarator: [
      (field_identifier)
      (qualified_identifier)
    ] @definition))

(class_specifier name: (type_identifier) @definition body: (_))
(alias_declaration name: (type_identifier) @definition)
(namespace_definition name: (_) @definition)

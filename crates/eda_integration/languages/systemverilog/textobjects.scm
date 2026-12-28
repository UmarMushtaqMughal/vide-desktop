[
  (function_declaration)
  (task_declaration)
  (class_constructor_declaration)
  (always_construct)
  (initial_construct)
] @function.around

(function_body_declaration (function_statement_or_null)+ @function.inside)
(task_body_declaration (statement_or_null)+ @function.inside)
(class_constructor_declaration (function_statement_or_null)+ @function.inside)
(always_construct (statement) @function.inside)
(initial_construct (statement_or_null) @function.inside)

[
  (module_declaration)
  (interface_declaration)
  (package_declaration)
  (program_declaration)
  (class_declaration)
  (covergroup_declaration)
] @class.around

(module_declaration (module_item)+ @class.inside)
(package_declaration (package_item)+ @class.inside)
(class_declaration (class_item)+ @class.inside)

[(one_line_comment)+ (block_comment)] @comment.around

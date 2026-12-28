(module_declaration
  (_ (module_keyword) @context
    name: (_) @name)) @item

(interface_declaration
  (_ "interface" @context
    name: (_) @name)) @item

(program_declaration
  (_ "program" @context
    name: (_) @name)) @item

(package_declaration
  "package" @context
  name: (_) @name) @item

(checker_declaration
  "checker" @context
  name: (_) @name) @item

(class_declaration
  "virtual"? @context
  "class" @context
  name: (_) @name) @item

(interface_class_declaration
  "interface" @context
  "class" @context
  name: (_) @name) @item

(function_declaration
  "function" @context
  (function_body_declaration
    (class_scope)? @name
    name: (_) @name)) @item

(task_declaration
  "task" @context
  (task_body_declaration
    (class_scope)? @name
    name: (_) @name)) @item

(class_constructor_declaration
  "function" @context
  .
  "new" @name) @item

(class_constructor_declaration
  "function" @context
  .
  (class_scope) @name
  .
  "new" @name) @item

(function_prototype
  "function" @context
  name: (_) @name) @item

(task_prototype
  "task" @context
  name: (_) @name) @item

(module_instantiation
  instance_type: (_) @context
  (hierarchical_instance
    (name_of_instance
      instance_name: (_) @name))) @item

(type_declaration
  "typedef" @context
  type_name: (_) @name) @item

(covergroup_declaration
  "covergroup" @context
  name: (_) @name) @item

(constraint_declaration
  "constraint" @context
  (simple_identifier) @name) @item

(property_declaration
  "property" @context
  name: (_) @name) @item

(sequence_declaration
  "sequence" @context
  name: (_) @name) @item

(modport_declaration
  "modport" @context
  (modport_item
    (simple_identifier) @name)) @item

; Blocks with a name

(generate_block
  "begin" @context
  name: (_) @name) @item

(always_construct
  (always_keyword) @context
  (statement (statement_item (seq_block . "begin" . ":" . (simple_identifier) @name)))) @item

(always_construct
  (always_keyword) @context
  (statement (statement_item (procedural_timing_control_statement
    (statement_or_null (statement (statement_item
      (seq_block . "begin" . ":" . (simple_identifier) @name)))))))) @item

(initial_construct
  "initial" @context
  (statement_or_null (statement (statement_item
    (seq_block . "begin" . ":" . (simple_identifier) @name))))) @item

; Of several patterns for one node, the last one counts.

[(simple_identifier) (escaped_identifier)] @variable

; Constants by convention, such as states and parameters.
((simple_identifier) @constant
  (#match? @constant "^[A-Z][A-Z0-9_]+$"))

[
  "accept_on" "alias" "always" "always_comb" "always_ff" "always_latch" "and" "assert" "assign"
  "assume" "automatic" "before" "begin" "bind" "bins" "binsof" "break" "buf" "bufif0" "bufif1"
  "case" "casex" "casez" "cell" "checker" "class" "clocking" "cmos" "config" "const"
  "constraint" "context" "continue" "cover" "covergroup" "coverpoint" "cross" "deassign"
  "default" "defparam" "design" "disable" "dist" "do" "edge" "else" "end" "endcase"
  "endchecker" "endclass" "endclocking" "endconfig" "endfunction" "endgenerate" "endgroup"
  "endinterface" "endmodule" "endpackage" "endprimitive" "endprogram" "endproperty"
  "endsequence" "endspecify" "endtable" "endtask" "enum" "eventually" "expect" "export"
  "extends" "extern" "final" "first_match" "for" "force" "foreach" "forever" "fork" "forkjoin"
  "function" "generate" "genvar" "global" "highz0" "highz1" "if" "iff" "ifnone" "ignore_bins"
  "illegal_bins" "implements" "implies" "import" "incdir" "include" "initial" "inout" "input"
  "inside" "instance" "interconnect" "interface" "intersect" "join" "join_any" "join_none"
  "large" "let" "liblist" "library" "local" "localparam" "macromodule" "matches" "medium"
  "modport" "module" "nand" "negedge" "nettype" "new" "nexttime" "nmos" "nor" "noshowcancelled"
  "not" "notif0" "notif1" "or" "output" "package" "packed" "parameter" "pmos" "posedge"
  "primitive" "priority" "program" "property" "protected" "pull0" "pull1" "pulldown" "pullup"
  "pulsestyle_ondetect" "pulsestyle_onevent" "pure" "rand" "randc" "randcase" "randsequence"
  "rcmos" "ref" "reject_on" "release" "repeat" "restrict" "return" "rnmos" "rpmos" "rtran"
  "rtranif0" "rtranif1" "s_always" "s_eventually" "s_nexttime" "s_until" "s_until_with"
  "scalared" "sequence" "showcancelled" "small" "soft" "solve" "specify" "specparam" "static"
  "strong" "strong0" "strong1" "struct" "sync_accept_on" "sync_reject_on" "table" "tagged"
  "task" "throughout" "timeprecision" "timeunit" "tran" "tranif0" "tranif1" "type" "typedef"
  "union" "unique" "unique0" "until" "until_with" "untyped" "use" "var" "vectored" "virtual"
  "wait" "wait_order" "weak" "weak0" "weak1" "while" "wildcard" "with" "within" "xnor" "xor"
  (always_keyword) (bins_keyword) (case_keyword) (class_item_qualifier) (edge_identifier)
  (join_keyword) (lifetime) (module_keyword) (random_qualifier) (unique_priority)
] @keyword

["this" "super"] @variable.special
"null" @constant.builtin

; Types

[
  (integer_vector_type) (integer_atom_type) (non_integer_type) (net_type)
  "string" "event" "signed" "unsigned" "chandle" "void" "void'"
] @type.builtin

(data_type (simple_identifier) @type)
(class_type (simple_identifier) @type)
(net_port_type (simple_identifier) @type)
(net_declaration (simple_identifier) @type)
(enum_base_type (simple_identifier) @type)
(interface_port_header (simple_identifier) @type)
(type_declaration type_name: (simple_identifier) @type)
(type_assignment name: (simple_identifier) @type)

(module_nonansi_header name: (simple_identifier) @type)
(module_ansi_header name: (simple_identifier) @type)
(interface_nonansi_header name: (simple_identifier) @type)
(interface_ansi_header name: (simple_identifier) @type)
(program_nonansi_header name: (simple_identifier) @type)
(program_ansi_header name: (simple_identifier) @type)
(checker_declaration name: (simple_identifier) @type)
(class_declaration name: (simple_identifier) @type)
(interface_class_declaration name: (simple_identifier) @type)
(covergroup_declaration name: (simple_identifier) @type)
(module_instantiation instance_type: (simple_identifier) @type)
(interface_instantiation instance_type: (simple_identifier) @type)
(program_instantiation instance_type: (simple_identifier) @type)
(checker_instantiation instance_type: (simple_identifier) @type)
(udp_instantiation instance_type: (simple_identifier) @type)

((simple_identifier) @type
  (#match? @type "^uvm_(void|object|transaction|component|root|test|env|agent|driver|monitor|scoreboard|subscriber|sequencer|sequence|sequence_item|phase|config_db|resource_db|factory|event|barrier|objection|comparer|packer|printer|reg|reg_block|reg_field|reg_map|mem|(blocking_|nonblocking_)?(put|get|peek|transport)_(port|export|imp)|analysis_(port|export|imp)|tlm_(analysis_)?fifo|(component|object)_registry|active_passive_enum|verbosity|severity|status_e)$"))

(package_declaration name: (simple_identifier) @namespace)
(package_import_item . (simple_identifier) @namespace)
(package_scope (simple_identifier) @namespace)

; Functions

(function_body_declaration name: (simple_identifier) @function)
(task_body_declaration name: (simple_identifier) @function)
(function_prototype name: (simple_identifier) @function)
(task_prototype name: (simple_identifier) @function)
(tf_call (simple_identifier) @function)
(tf_call (hierarchical_identifier (simple_identifier) @function .))
(method_call_body name: (simple_identifier) @function.method)
[(system_tf_identifier) "$fatal" "$error" "$warning" "$info" "$stop" "$finish" "$exit"] @function.builtin

; Ports, parameters and arguments

(port (simple_identifier) @variable.parameter)
(ansi_port_declaration port_name: (simple_identifier) @variable.parameter)
(list_of_port_identifiers (simple_identifier) @variable.parameter)
(list_of_variable_identifiers (simple_identifier) @variable.parameter)
(param_assignment (simple_identifier) @variable.parameter)
(tf_port_item name: (simple_identifier) @variable.parameter)
(named_port_connection port_name: (simple_identifier) @variable.parameter)
(named_parameter_assignment (simple_identifier) @variable.parameter)

(name_of_instance instance_name: (simple_identifier) @variable)
(enum_name_declaration (simple_identifier) @constant)
(seq_block (simple_identifier) @label)
(par_block (simple_identifier) @label)
(generate_block name: (simple_identifier) @label)

; Literals

[(integral_number) (unsigned_number) (real_number) (time_literal) (unbased_unsized_literal) "1step"] @number
[(string_literal) (quoted_string) (system_lib_string)] @string

; Compiler directives and macros

[
  "`include" "`define" "`undef" "`ifdef" "`ifndef" "`elsif" "`else" "`endif" "`timescale"
  "`default_nettype" "`unconnected_drive" "`line" "`pragma" "`begin_keywords" "`__FILE__" "`__LINE__"
  (resetall_compiler_directive) (undefineall_compiler_directive) (celldefine_compiler_directive)
  (endcelldefine_compiler_directive) (endkeywords_directive)
] @function.macro
(text_macro_name (simple_identifier) @function.macro)
(text_macro_usage "`" @function.macro)
(text_macro_usage (simple_identifier) @function.macro)

; Punctuation

[";" ":" "," "::" "."] @punctuation.delimiter
["(" ")" "[" "]" "{" "}" "'{"] @punctuation.bracket
[
  "=" "+" "-" "*" "/" "%" "**" "<" "<=" ">" ">=" "==" "!=" "===" "!==" "==?" "&&" "||" "!" "~" "&"
  "~&" "|" "~|" "^" "~^" "<<" ">>" "<<<" ">>>" "?" "@" "#" "##" "->" "->>" "|->" "|=>" "+:" "-:" ":="
  ":/" (assignment_operator) (unary_operator) (inc_or_dec_operator)
] @operator

(attribute_instance) @attribute

[(one_line_comment) (block_comment)] @comment

; An unfinished block has an `end` of length zero that the parser made up. The comparisons leave
; such a block out, or the line below the last statement would be outdented while the block is
; still being typed. Until the end is there, the patterns in config.toml indent its first line.
(_ "(" ")" @end (#eq? @end ")")) @indent
(_ "[" "]" @end (#eq? @end "]")) @indent
(_ "{" "}" @end (#eq? @end "}")) @indent
(_ "'{" "}" @end (#eq? @end "}")) @indent

(_ "begin" "end" @end (#eq? @end "end")) @indent
(par_block (join_keyword) @end (#match? @end "join")) @indent
(generate_region "endgenerate" @end (#eq? @end "endgenerate")) @indent
(case_statement "endcase" @end (#eq? @end "endcase")) @indent
(case_generate_construct "endcase" @end (#eq? @end "endcase")) @indent
(clocking_declaration "endclocking" @end (#eq? @end "endclocking")) @indent
(checker_declaration "endchecker" @end (#eq? @end "endchecker")) @indent

; The content begins below the header, which can take several lines.
(module_declaration
  [(module_ansi_header ";" @start) (module_nonansi_header ";" @start)]
  "endmodule" @end (#eq? @end "endmodule")) @indent
(interface_declaration
  [(interface_ansi_header ";" @start) (interface_nonansi_header ";" @start)]
  "endinterface" @end (#eq? @end "endinterface")) @indent
(program_declaration
  [(program_ansi_header ";" @start) (program_nonansi_header ";" @start)]
  "endprogram" @end (#eq? @end "endprogram")) @indent
(package_declaration name: (_) . ";" @start
  "endpackage" @end (#eq? @end "endpackage")) @indent
(class_declaration ";" @start "endclass" @end (#eq? @end "endclass")) @indent
(interface_class_declaration ";" @start "endclass" @end (#eq? @end "endclass")) @indent
(covergroup_declaration ";" @start "endgroup" @end (#eq? @end "endgroup")) @indent
(function_body_declaration [name: (_) ")"] . ";" @start
  "endfunction" @end (#eq? @end "endfunction")) @indent
(task_body_declaration [name: (_) ")"] . ";" @start
  "endtask" @end (#eq? @end "endtask")) @indent
(class_constructor_declaration "function" . (class_scope)? . "new"
  . "(" . (class_constructor_arg_list)? . ")" . ";" @start
  "endfunction" @end (#eq? @end "endfunction")) @indent
(class_constructor_declaration "function" . (class_scope)? . "new" . ";" @start
  "endfunction" @end (#eq? @end "endfunction")) @indent
(property_declaration [name: (_) ")"] . ";" @start
  "endproperty" @end (#eq? @end "endproperty")) @indent
(sequence_declaration [name: (_) ")"] . ";" @start
  "endsequence" @end (#eq? @end "endsequence")) @indent

; A single statement below its condition. Only of a simple one it is certain that it ends where the
; parser says: a block may lack its `end`.
(conditional_statement [")" "else"] @start
  . (statement_or_null (statement (statement_item [
    (blocking_assignment) (nonblocking_assignment) (subroutine_call_statement)
    (jump_statement) (event_trigger) (disable_statement) (wait_statement)
  ]))) @indent)
(loop_statement [")" "forever"] @start
  . (statement_or_null (statement (statement_item [
    (blocking_assignment) (nonblocking_assignment) (subroutine_call_statement)
    (jump_statement) (event_trigger) (disable_statement) (wait_statement)
  ]))) @indent)
(procedural_timing_control_statement (_) @start
  . (statement_or_null (statement (statement_item [
    (blocking_assignment) (nonblocking_assignment) (subroutine_call_statement)
    (jump_statement) (event_trigger) (disable_statement) (wait_statement)
  ]))) @indent)
(case_item ":" @start
  . (statement_or_null (statement (statement_item [
    (blocking_assignment) (nonblocking_assignment) (subroutine_call_statement)
    (jump_statement) (event_trigger) (disable_statement) (wait_statement)
  ]))) @indent)
(initial_construct "initial" @start
  . (statement_or_null (statement (statement_item [
    (blocking_assignment) (nonblocking_assignment) (subroutine_call_statement)
  ]))) @indent)
(always_construct (always_keyword) @start
  . (statement (statement_item [
    (blocking_assignment) (nonblocking_assignment) (subroutine_call_statement)
  ])) @indent)

; An `else` belongs to the `if` above it, and `endmodule` to its `module`, see config.toml.
(conditional_statement) @start.if
(if_generate_construct) @start.if
(module_declaration) @start.module
(interface_declaration) @start.interface
(program_declaration) @start.program
(package_declaration) @start.package
(class_declaration) @start.class
(interface_class_declaration) @start.class

; Long statements.
[
  (continuous_assign)
  (blocking_assignment)
  (nonblocking_assignment)
  (struct_union_member)
] @indent

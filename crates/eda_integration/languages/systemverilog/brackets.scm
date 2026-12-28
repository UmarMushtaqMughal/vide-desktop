("(" @open ")" @close)
("[" @open "]" @close)
("{" @open "}" @close)
("'{" @open "}" @close)

(("\"" @open "\"" @close)
  (#set! rainbow.exclude))

(("begin" @open "end" @close)
  (#set! rainbow.exclude))

((par_block "fork" @open (join_keyword) @close)
  (#set! rainbow.exclude))

((case_statement (case_keyword) @open "endcase" @close)
  (#set! rainbow.exclude))

((module_declaration (_ (module_keyword) @open) "endmodule" @close)
  (#set! rainbow.exclude))

((interface_declaration (_ "interface" @open) "endinterface" @close)
  (#set! rainbow.exclude))

((package_declaration "package" @open "endpackage" @close)
  (#set! rainbow.exclude))

((class_declaration "class" @open "endclass" @close)
  (#set! rainbow.exclude))

((function_declaration "function" @open (function_body_declaration "endfunction" @close))
  (#set! rainbow.exclude))

((class_constructor_declaration "function" @open "endfunction" @close)
  (#set! rainbow.exclude))

((task_declaration "task" @open (task_body_declaration "endtask" @close))
  (#set! rainbow.exclude))

((generate_region "generate" @open "endgenerate" @close)
  (#set! rainbow.exclude))

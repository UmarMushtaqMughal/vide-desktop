class {{name}} extends uvm_sequence_item;

  {{cursor}}// TODO: add the fields, `rand` for those a sequence chooses.

  `uvm_object_utils({{name}})

  function new(string name = "{{name}}");
    super.new(name);
  endfunction

  function string convert2string();
    return super.convert2string();
  endfunction

endclass

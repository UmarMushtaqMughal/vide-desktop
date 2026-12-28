class {{name}} extends uvm_test;

  `uvm_component_utils({{name}})

  function new(string name = "{{name}}", uvm_component parent = null);
    super.new(name, parent);
  endfunction

  function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    {{cursor}}// TODO: create the environment.
  endfunction

  task run_phase(uvm_phase phase);
    phase.raise_objection(this);
    // TODO: start a sequence.
    phase.drop_objection(this);
  endtask

endclass

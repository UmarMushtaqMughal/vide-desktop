class {{name}} extends uvm_scoreboard;

  uvm_analysis_imp #(uvm_sequence_item, {{name}}) observed;

  `uvm_component_utils({{name}})

  function new(string name, uvm_component parent);
    super.new(name, parent);
  endfunction

  function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    observed = new("observed", this);
  endfunction

  function void write(uvm_sequence_item item);
    {{cursor}}// TODO: compare item with what it should be.
  endfunction

  task run_phase(uvm_phase phase);
    super.run_phase(phase);
  endtask

endclass

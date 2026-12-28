class {{name}} extends uvm_monitor;

  uvm_analysis_port #(uvm_sequence_item) observed;

  `uvm_component_utils({{name}})

  function new(string name, uvm_component parent);
    super.new(name, parent);
  endfunction

  function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    observed = new("observed", this);
    // TODO: get the virtual interface from uvm_config_db.
  endfunction

  task run_phase(uvm_phase phase);
    {{cursor}}// TODO: watch the pins and call observed.write(item).
  endtask

endclass

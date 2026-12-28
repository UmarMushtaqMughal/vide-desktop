class {{name}} extends uvm_agent;

  `uvm_component_utils({{name}})

  function new(string name, uvm_component parent);
    super.new(name, parent);
  endfunction

  function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    {{cursor}}// TODO: create the monitor.
    if (get_is_active() == UVM_ACTIVE) begin
      // TODO: create the sequencer and the driver.
    end
  endfunction

  function void connect_phase(uvm_phase phase);
    super.connect_phase(phase);
    // TODO: driver.seq_item_port.connect(sequencer.seq_item_export);
  endfunction

endclass

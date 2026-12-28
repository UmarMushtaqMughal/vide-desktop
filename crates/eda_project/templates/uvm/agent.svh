class {{name}}_agent extends uvm_agent;

  uvm_sequencer #({{name}}_item) sequencer;
  {{name}}_driver                driver;
  {{name}}_monitor               monitor;

  `uvm_component_utils({{name}}_agent)

  function new(string name, uvm_component parent);
    super.new(name, parent);
  endfunction

  function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    monitor = {{name}}_monitor::type_id::create("monitor", this);
    if (get_is_active() == UVM_ACTIVE) begin
      sequencer = uvm_sequencer#({{name}}_item)::type_id::create("sequencer", this);
      driver    = {{name}}_driver::type_id::create("driver", this);
    end
  endfunction

  function void connect_phase(uvm_phase phase);
    super.connect_phase(phase);
    if (get_is_active() == UVM_ACTIVE) driver.seq_item_port.connect(sequencer.seq_item_export);
  endfunction

endclass

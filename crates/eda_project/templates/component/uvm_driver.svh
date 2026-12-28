class {{name}} extends uvm_driver #(uvm_sequence_item);

  `uvm_component_utils({{name}})

  function new(string name, uvm_component parent);
    super.new(name, parent);
  endfunction

  function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    // TODO: get the virtual interface from uvm_config_db.
  endfunction

  task run_phase(uvm_phase phase);
    forever begin
      seq_item_port.get_next_item(req);
      {{cursor}}// TODO: drive req onto the pins.
      seq_item_port.item_done();
    end
  endtask

endclass

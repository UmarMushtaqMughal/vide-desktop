class {{name}}_driver extends uvm_driver #({{name}}_item);

  virtual {{name}}_if vif;

  `uvm_component_utils({{name}}_driver)

  function new(string name, uvm_component parent);
    super.new(name, parent);
  endfunction

  function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    if (!uvm_config_db#(virtual {{name}}_if)::get(this, "", "vif", vif))
      `uvm_fatal("CONFIG", "tb_top did not set the virtual interface vif")
  endfunction

  // Changes the inputs at the falling edge. The design samples them at the rising one.
  task run_phase(uvm_phase phase);
    vif.in_valid <= 1'b0;
    @(posedge vif.rst_n);
    forever begin
      seq_item_port.get_next_item(req);
      @(negedge vif.clk);
      vif.in_valid <= 1'b1;
      vif.a        <= req.a;
      vif.b        <= req.b;
      @(negedge vif.clk);
      vif.in_valid <= 1'b0;
      seq_item_port.item_done();
    end
  endtask

endclass

typedef uvm_sequencer #(alu_item) alu_sequencer;

class alu_driver extends uvm_driver #(alu_item);

  virtual alu_if vif;

  `uvm_component_utils(alu_driver)

  function new(string name, uvm_component parent);
    super.new(name, parent);
  endfunction

  virtual function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    if (!uvm_config_db#(virtual alu_if)::get(this, "", "vif", vif))
      `uvm_fatal("NOVIF", "no virtual interface was set for the driver")
  endfunction

  virtual task run_phase(uvm_phase phase);
    vif.in_valid = 1'b0;
    wait (vif.rst_n === 1'b1);
    forever begin
      seq_item_port.get_next_item(req);
      @(negedge vif.clk);
      vif.in_valid = 1'b1;
      vif.op       = req.op;
      vif.a        = req.a;
      vif.b        = req.b;
      @(negedge vif.clk);
      vif.in_valid = 1'b0;
      seq_item_port.item_done();
    end
  endtask

endclass

class alu_monitor extends uvm_monitor;

  virtual alu_if vif;
  uvm_analysis_port #(alu_item) ap;

  `uvm_component_utils(alu_monitor)

  function new(string name, uvm_component parent);
    super.new(name, parent);
    ap = new("ap", this);
  endfunction

  virtual function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    if (!uvm_config_db#(virtual alu_if)::get(this, "", "vif", vif))
      `uvm_fatal("NOVIF", "no virtual interface was set for the monitor")
  endfunction

  virtual task run_phase(uvm_phase phase);
    alu_item item;
    forever begin
      @(posedge vif.clk);
      if (vif.rst_n && vif.in_valid) begin
        item = alu_item::type_id::create("item");
        item.op = vif.op;
        item.a  = vif.a;
        item.b  = vif.b;
        @(negedge vif.clk);
        item.result = vif.result;
        item.carry  = vif.carry;
        `uvm_info("MON", item.convert2string(), UVM_HIGH)
        ap.write(item);
      end
    end
  endtask

endclass

class alu_agent extends uvm_agent;

  alu_driver    driver;
  alu_monitor   monitor;
  alu_sequencer sequencer;

  `uvm_component_utils(alu_agent)

  function new(string name, uvm_component parent);
    super.new(name, parent);
  endfunction

  virtual function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    monitor = alu_monitor::type_id::create("monitor", this);
    if (get_is_active() == UVM_ACTIVE) begin
      driver    = alu_driver::type_id::create("driver", this);
      sequencer = alu_sequencer::type_id::create("sequencer", this);
    end
  endfunction

  virtual function void connect_phase(uvm_phase phase);
    if (get_is_active() == UVM_ACTIVE)
      driver.seq_item_port.connect(sequencer.seq_item_export);
  endfunction

endclass

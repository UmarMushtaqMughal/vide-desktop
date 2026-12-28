// Joins the numbers with the sum that follows one clock later.
class {{name}}_monitor extends uvm_monitor;

  virtual {{name}}_if vif;
  uvm_analysis_port #({{name}}_item) observed;

  `uvm_component_utils({{name}}_monitor)

  function new(string name, uvm_component parent);
    super.new(name, parent);
  endfunction

  function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    observed = new("observed", this);
    if (!uvm_config_db#(virtual {{name}}_if)::get(this, "", "vif", vif))
      `uvm_fatal("CONFIG", "tb_top did not set the virtual interface vif")
  endfunction

  task run_phase(uvm_phase phase);
    {{name}}_item waiting[$];
    {{name}}_item item;
    forever begin
      @(posedge vif.clk);
      if (vif.rst_n && vif.out_valid) begin
        if (waiting.size() == 0) begin
          `uvm_error("MONITOR", "a sum without an addition")
        end else begin
          item = waiting.pop_front();
          item.sum = vif.sum;
          observed.write(item);
        end
      end
      if (vif.rst_n && vif.in_valid) begin
        item = {{name}}_item::type_id::create("item");
        item.a = vif.a;
        item.b = vif.b;
        waiting.push_back(item);
      end
    end
  endtask

endclass

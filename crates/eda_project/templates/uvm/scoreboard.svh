class {{name}}_scoreboard extends uvm_scoreboard;

  uvm_analysis_imp #({{name}}_item, {{name}}_scoreboard) observed;
  int unsigned checked = 0;

  `uvm_component_utils({{name}}_scoreboard)

  function new(string name, uvm_component parent);
    super.new(name, parent);
  endfunction

  function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    observed = new("observed", this);
  endfunction

  function void write({{name}}_item item);
    bit [8:0] wanted = {1'b0, item.a} + {1'b0, item.b};
    checked++;
    if (item.sum != wanted)
      `uvm_error("SCORE", $sformatf("%s instead of %0d", item.convert2string(), wanted))
  endfunction

  function void check_phase(uvm_phase phase);
    super.check_phase(phase);
    if (checked == 0) `uvm_error("SCORE", "nothing was checked")
  endfunction

  function void report_phase(uvm_phase phase);
    super.report_phase(phase);
    `uvm_info("SCORE", $sformatf("checked %0d sums", checked), UVM_LOW)
  endfunction

endclass

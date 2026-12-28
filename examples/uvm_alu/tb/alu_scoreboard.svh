class alu_scoreboard extends uvm_scoreboard;

  uvm_analysis_imp #(alu_item, alu_scoreboard) imp;
  int unsigned checked;

  `uvm_component_utils(alu_scoreboard)

  function new(string name, uvm_component parent);
    super.new(name, parent);
    imp = new("imp", this);
  endfunction

  virtual function void write(alu_item item);
    logic [8:0] want;
    case (item.op)
      OP_ADD:  want = {1'b0, item.a} + {1'b0, item.b};
      OP_SUB:  want = {1'b0, item.a} - {1'b0, item.b};
      OP_AND:  want = {1'b0, item.a & item.b};
      OP_OR:   want = {1'b0, item.a | item.b};
      OP_XOR:  want = {1'b0, item.a ^ item.b};
      OP_SHL:  want = {1'b0, item.a} << item.b[2:0];
      default: want = '0;
    endcase
    checked++;
    if ({item.carry, item.result} !== want)
      `uvm_error("MISMATCH",
                 $sformatf("%s, expected %0b_%02h", item.convert2string(), want[8], want[7:0]))
  endfunction

  virtual function void report_phase(uvm_phase phase);
    `uvm_info("SCORE", $sformatf("checked %0d results", checked), UVM_LOW)
    if (checked == 0) `uvm_error("EMPTY", "the scoreboard never saw a transaction")
  endfunction

endclass

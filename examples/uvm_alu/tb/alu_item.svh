class alu_item extends uvm_sequence_item;

  rand op_e        op;
  rand logic [7:0] a;
  rand logic [7:0] b;
  logic [7:0]      result;
  logic            carry;

  // Lean on the corners without starving the middle of the range.
  constraint c_operands {
    a dist { 8'h00 := 2, 8'h80 := 1, 8'hff := 2, [8'h01 : 8'hfe] :/ 95 };
    b dist { 8'h00 := 2, 8'h80 := 1, 8'hff := 2, [8'h01 : 8'hfe] :/ 95 };
  }
  constraint c_op { op inside {OP_ADD, OP_SUB, OP_AND, OP_OR, OP_XOR, OP_SHL}; }

  `uvm_object_utils(alu_item)

  function new(string name = "alu_item");
    super.new(name);
  endfunction

  virtual function string convert2string();
    return $sformatf("%s a=%02h b=%02h -> %0b_%02h", op.name(), a, b, carry, result);
  endfunction

endclass

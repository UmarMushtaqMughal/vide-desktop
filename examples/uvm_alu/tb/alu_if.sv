interface alu_if (input logic clk);
  import alu_pkg::*;

  logic       rst_n;
  logic       in_valid;
  op_e        op;
  logic [7:0] a;
  logic [7:0] b;
  logic       out_valid;
  logic [7:0] result;
  logic       carry;
endinterface

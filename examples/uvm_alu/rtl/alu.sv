// Single-cycle registered ALU.
//
// ALU_PLANTED_BUG (set in ide.toml) drops the borrow when 8'h80 is subtracted, so that a
// seed sweep has something to find. Remove the define and every seed passes.
module alu
  import alu_pkg::*;
#(
  parameter int unsigned W = 8
) (
  input  logic         clk,
  input  logic         rst_n,
  input  logic         in_valid,
  input  op_e          op,
  input  logic [W-1:0] a,
  input  logic [W-1:0] b,
  output logic         out_valid,
  output logic [W-1:0] result,
  output logic         carry
);

  logic [W:0] wide;

  always_comb begin
    unique case (op)
      OP_ADD:  wide = {1'b0, a} + {1'b0, b};
      OP_SUB:  wide = {1'b0, a} - {1'b0, b};
      OP_AND:  wide = {1'b0, a & b};
      OP_OR:   wide = {1'b0, a | b};
      OP_XOR:  wide = {1'b0, a ^ b};
      OP_SHL:  wide = {1'b0, a} << b[2:0];
      default: wide = '0;
    endcase
`ifdef ALU_PLANTED_BUG
    if (op == OP_SUB && b == 8'h80) wide[W] = 1'b0;
`endif
  end

  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n) begin
      out_valid <= 1'b0;
      result    <= '0;
      carry     <= 1'b0;
    end else begin
      out_valid <= in_valid;
      if (in_valid) begin
        result <= wide[W-1:0];
        carry  <= wide[W];
      end
    end
  end

endmodule

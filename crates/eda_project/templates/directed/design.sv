`timescale 1ns/1ps

// Counts up while enabled and starts over after LAST. Replace it with your design.
module {{name}} #(
  parameter logic [7:0] LAST = 8'd9
) (
  input  logic       clk,
  input  logic       rst_n,
  input  logic       enable,
  output logic [7:0] count,
  output logic       wrapped
);

  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n) begin
      count   <= '0;
      wrapped <= 1'b0;
    end else begin
      wrapped <= enable && count == LAST;
      if (enable) count <= (count == LAST) ? '0 : count + 8'd1;
    end
  end

endmodule

`timescale 1ns/1ps

// A synchronous counter. Change WIDTH to see the bus and its wrap point change.
module {{name}} #(parameter WIDTH = 4) (
  input  wire             clk,
  input  wire             rst_n,
  input  wire             enable,
  output reg  [WIDTH-1:0] count
);
  always @(posedge clk) begin
    if (!rst_n)
      count <= {WIDTH{1'b0}};
    else if (enable)
      count <= count + 1'b1;
  end
endmodule

`timescale 1ns/1ps

// The pins of the design as the driver and the monitor see them.
interface {{name}}_if (
  input logic clk
);
  logic       rst_n;
  logic       in_valid;
  logic [7:0] a;
  logic [7:0] b;
  logic       out_valid;
  logic [8:0] sum;
endinterface

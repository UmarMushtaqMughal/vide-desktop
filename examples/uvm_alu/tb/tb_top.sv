`timescale 1ns/1ps

module tb_top;

  import uvm_pkg::*;
  import alu_pkg::*;
  import alu_tb_pkg::*;

  logic clk = 1'b0;
  always #5 clk = ~clk;

  alu_if vif (.clk);

  alu dut (
    .clk,
    .rst_n     (vif.rst_n),
    .in_valid  (vif.in_valid),
    .op        (vif.op),
    .a         (vif.a),
    .b         (vif.b),
    .out_valid (vif.out_valid),
    .result    (vif.result),
    .carry     (vif.carry)
  );

  initial begin
    vif.rst_n = 1'b0;
    repeat (3) @(negedge clk);
    vif.rst_n = 1'b1;
  end

  initial begin
    uvm_config_db#(virtual alu_if)::set(null, "uvm_test_top.*", "vif", vif);
    run_test();
  end

endmodule

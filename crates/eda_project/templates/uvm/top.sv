`timescale 1ns/1ps

module tb_top;

  import uvm_pkg::*;
  import {{name}}_tb_pkg::*;

  logic clk;
  initial begin : clock
    clk = 1'b0;
    forever #5 clk = ~clk;
  end

  {{name}}_if vif (.clk(clk));

  {{name}} dut (
    .clk(clk),
    .rst_n(vif.rst_n),
    .in_valid(vif.in_valid),
    .a(vif.a),
    .b(vif.b),
    .out_valid(vif.out_valid),
    .sum(vif.sum)
  );

  initial begin : reset
    vif.rst_n = 1'b0;
    repeat (3) @(negedge clk);
    vif.rst_n = 1'b1;
  end

  initial begin : run
    uvm_config_db#(virtual {{name}}_if)::set(null, "uvm_test_top.*", "vif", vif);
    // The test comes from `uvm.test` in ide.toml.
    run_test();
  end

endmodule

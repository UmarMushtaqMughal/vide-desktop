`timescale 1ns/1ps

module {{name}}_tb;
  reg clk;
  reg rst_n;
  reg enable;
  wire [3:0] count;
  integer i;

  {{name}} #(.WIDTH(4)) dut (.clk(clk), .rst_n(rst_n), .enable(enable), .count(count));

  initial clk = 1'b0;
  always #5 clk = ~clk;

  // Drive and sample away from the DUT's rising clock edge.
  task check;
    input [3:0] expected;
    begin
      if (count !== expected) begin
        $display("FAIL: count=%h, expected=%h", count, expected);
        $stop;  // VIDE runs vvp with -N, so a failed check exits with an error.
      end
    end
  endtask

  initial begin
    $dumpfile("{{name}}_tb.fst");
    $dumpvars(0, {{name}}_tb);
    rst_n = 1'b0;
    enable = 1'b0;
    @(negedge clk);
    check(4'd0);
    rst_n = 1'b1;
    enable = 1'b1;
    // 16 wraps to 0; two more counts make a nonzero value to hold.
    for (i = 1; i <= 18; i = i + 1) begin
      @(negedge clk);
      check(i[3:0]);
    end
    enable = 1'b0;
    repeat (2) begin
      @(negedge clk);
      check(4'd2);
    end
    $display("PASS: reset, count, wrap and hold");
    $finish;
  end
endmodule

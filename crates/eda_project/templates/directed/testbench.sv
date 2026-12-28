`timescale 1ns/1ps

module {{name}}_tb;

  localparam logic [7:0] LAST = 8'd5;

  logic       clk;
  logic       rst_n;
  logic       enable;
  logic [7:0] count;
  logic       wrapped;
  int         errors = 0;

  {{name}} #(
    .LAST(LAST)
  ) dut (
    .clk(clk),
    .rst_n(rst_n),
    .enable(enable),
    .count(count),
    .wrapped(wrapped)
  );

  initial begin : clock
    clk = 1'b0;
    forever #5 clk = ~clk;
  end

  initial begin : waves
    $dumpfile("{{name}}_tb.fst");
    $dumpvars(0, {{name}}_tb);
  end

  // Compares half a period after the clock edge, when the outputs have settled.
  task automatic check(input logic [7:0] wanted_count, input logic wanted_wrapped);
    @(negedge clk);
    if (count !== wanted_count || wrapped !== wanted_wrapped) begin
      errors = errors + 1;
      $error("count %0d, wrapped %b instead of count %0d, wrapped %b", count, wrapped,
             wanted_count, wanted_wrapped);
    end
  endtask

  initial begin : stimulus
    rst_n  = 1'b0;
    enable = 1'b0;
    repeat (3) @(negedge clk);
    rst_n = 1'b1;
    check(8'd0, 1'b0);

    enable = 1'b1;
    for (int i = 1; i <= 5; i++) check(i[7:0], 1'b0);
    check(8'd0, 1'b1);
    check(8'd1, 1'b0);

    enable = 1'b0;
    check(8'd1, 1'b0);

    if (errors != 0) $fatal(1, "%0d checks failed", errors);
    $display("all checks passed");
    $finish;
  end

endmodule

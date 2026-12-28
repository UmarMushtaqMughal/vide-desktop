`timescale 1ns/1ps

module tb_fifo;

  localparam int unsigned DATA_W = 32;
  localparam int unsigned LOG2_D = 3;

  logic              clk = 1'b0;
  logic              rst_n = 1'b0;
  logic              wr_valid = 1'b0;
  logic              wr_ready;
  logic [DATA_W-1:0] wr_data = '0;
  logic              rd_valid;
  logic              rd_ready = 1'b0;
  logic [DATA_W-1:0] rd_data;
  logic [LOG2_D:0]   level;

  int unsigned cycles = 400;
  int unsigned checked = 0;
  int unsigned errors = 0;
  logic [DATA_W-1:0] expected [$];

  always #5 clk = ~clk;

  sync_fifo #(.DATA_W(DATA_W), .LOG2_D(LOG2_D)) dut (
    .clk, .rst_n,
    .wr_valid, .wr_ready, .wr_data,
    .rd_valid, .rd_ready, .rd_data,
    .level
  );

  // Scoreboard: sample on the active edge, before the stimulus below moves.
  always @(posedge clk) begin
    if (rst_n && rd_valid && rd_ready) begin
      automatic logic [DATA_W-1:0] want = expected.pop_front();
      checked++;
      if (rd_data !== want) begin
        errors++;
        $error("read %08h, expected %08h", rd_data, want);
      end
    end
    if (rst_n && wr_valid && wr_ready) expected.push_back(wr_data);
  end

  initial begin
    if ($value$plusargs("cycles=%d", cycles)) $display("running %0d cycles", cycles);
    repeat (4) @(negedge clk);
    rst_n = 1'b1;
    for (int unsigned i = 0; i < cycles; i++) begin
      @(negedge clk);
      wr_valid = ($urandom_range(0, 99) < 60);
      wr_data  = $urandom;
      rd_ready = ($urandom_range(0, 99) < 50);
    end
    wr_valid = 1'b0;
    rd_ready = 1'b1;
    repeat (20) @(negedge clk);
    $display("checked %0d words, %0d errors, first draw %08h", checked, errors, wr_data);
    if (errors != 0) $fatal(1, "scoreboard mismatch");
    $finish;
  end

endmodule

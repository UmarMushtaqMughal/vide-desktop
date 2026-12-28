`include "fifo_defs.svh"

module sync_fifo #(
  parameter int unsigned DATA_W = 32,
  parameter int unsigned LOG2_D = `FIFO_DEPTH_LOG2
) (
  input  logic              clk,
  input  logic              rst_n,

  input  logic              wr_valid,
  output logic              wr_ready,
  input  logic [DATA_W-1:0] wr_data,

  output logic              rd_valid,
  input  logic              rd_ready,
  output logic [DATA_W-1:0] rd_data,

  output logic [LOG2_D:0]   level
);

  logic [LOG2_D:0] wr_ptr;
  logic [LOG2_D:0] rd_ptr;
  logic            push;
  logic            pop;
  logic            full;
  logic            empty;

  logic [DATA_W-1:0] mem [2**LOG2_D];

  assign empty    = (wr_ptr == rd_ptr);
  assign full     = (wr_ptr[LOG2_D] != rd_ptr[LOG2_D])
                 && (wr_ptr[LOG2_D-1:0] == rd_ptr[LOG2_D-1:0]);
  assign wr_ready = !full;
  assign rd_valid = !empty;
  assign push     = wr_valid && wr_ready;
  assign pop      = rd_valid && rd_ready;
  assign level    = wr_ptr - rd_ptr;

  fifo_ptr #(.WIDTH(LOG2_D + 1)) u_wr_ptr (.clk, .rst_n, .inc(push), .ptr(wr_ptr));
  fifo_ptr #(.WIDTH(LOG2_D + 1)) u_rd_ptr (.clk, .rst_n, .inc(pop),  .ptr(rd_ptr));

  always_ff @(posedge clk) begin
    if (push) mem[wr_ptr[LOG2_D-1:0]] <= wr_data;
  end

  assign rd_data = mem[rd_ptr[LOG2_D-1:0]];

endmodule

// Binary pointer with one extra wrap bit, used for both the read and the write side.
module fifo_ptr #(
  parameter int unsigned WIDTH = 4
) (
  input  logic             clk,
  input  logic             rst_n,
  input  logic             inc,
  output logic [WIDTH-1:0] ptr
);

  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n)   ptr <= '0;
    else if (inc) ptr <= ptr + 1'b1;
  end

endmodule

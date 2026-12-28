// "Breathing" LED: a triangle wave sets the duty cycle of a PWM.
module breather #(
  parameter int unsigned BITS = 5
) (
  input  logic            clk_i,
  input  logic            rst_ni,
  input  logic            freeze,
  output logic [BITS-1:0] duty,
  output logic            led
);

  logic [BITS-1:0] phase;
  logic            falling;

  always_ff @(posedge clk_i or negedge rst_ni) begin
    if (!rst_ni) begin
      phase   <= '0;
      duty    <= '0;
      falling <= 1'b0;
    end else begin
      phase <= phase + 1'b1;
      if (&phase && !freeze) begin
        if (falling) duty <= duty - 1'b1;
        else         duty <= duty + 1'b1;
        if (duty == {{(BITS - 1){1'b1}}, 1'b0} && !falling) falling <= 1'b1;
        if (duty == {{(BITS - 1){1'b0}}, 1'b1} && falling)  falling <= 1'b0;
      end
    end
  end

  assign led = phase < duty;

endmodule

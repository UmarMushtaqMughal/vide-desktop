`timescale 1ns/1ps

module tb_pass_gate;
  wire a, b;
  reg  on = 1'b0;
  reg  drive = 1'b0;

  assign a = drive;
  pass_gate dut (.a(a), .b(b), .on(on));

  initial begin
    #10 if (b !== 1'bz) $error("open switch: b is %b, expected z", b);
    on = 1'b1;
    drive = 1'b1;
    #10 if (b !== 1'b1) $error("closed switch: b is %b, expected 1", b);
    $display("switch checked");
    $finish;
  end
endmodule

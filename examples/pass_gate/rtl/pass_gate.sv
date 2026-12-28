module pass_gate (
  inout wire a,
  inout wire b,
  input wire on
);
  tranif1 u_switch (a, b, on);
endmodule

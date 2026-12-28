`timescale 1ns/1ps

package {{name}}_tb_pkg;

  import uvm_pkg::*;
  `include "uvm_macros.svh"

  `include "{{name}}_item.svh"
  `include "{{name}}_sequence.svh"
  `include "{{name}}_driver.svh"
  `include "{{name}}_monitor.svh"
  `include "{{name}}_agent.svh"
  `include "{{name}}_scoreboard.svh"
  `include "{{name}}_env.svh"
  `include "{{name}}_test.svh"

endpackage

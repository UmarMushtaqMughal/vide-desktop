class {{name}} extends uvm_env;

  `uvm_component_utils({{name}})

  function new(string name, uvm_component parent);
    super.new(name, parent);
  endfunction

  function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    {{cursor}}// TODO: create the agents and the scoreboard.
  endfunction

  function void connect_phase(uvm_phase phase);
    super.connect_phase(phase);
    // TODO: connect the monitors to the scoreboard.
  endfunction

endclass

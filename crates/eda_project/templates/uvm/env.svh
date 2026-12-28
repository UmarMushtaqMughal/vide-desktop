class {{name}}_env extends uvm_env;

  {{name}}_agent      agent;
  {{name}}_scoreboard scoreboard;

  `uvm_component_utils({{name}}_env)

  function new(string name, uvm_component parent);
    super.new(name, parent);
  endfunction

  function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    agent      = {{name}}_agent::type_id::create("agent", this);
    scoreboard = {{name}}_scoreboard::type_id::create("scoreboard", this);
  endfunction

  function void connect_phase(uvm_phase phase);
    super.connect_phase(phase);
    agent.monitor.observed.connect(scoreboard.observed);
  endfunction

endclass

class alu_env extends uvm_env;

  alu_agent      agents [1];
  alu_scoreboard scoreboard;

  `uvm_component_utils(alu_env)

  function new(string name, uvm_component parent);
    super.new(name, parent);
  endfunction

  virtual function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    foreach (agents[i]) agents[i] = alu_agent::type_id::create($sformatf("agents[%0d]", i), this);
    scoreboard = alu_scoreboard::type_id::create("scoreboard", this);
  endfunction

  virtual function void connect_phase(uvm_phase phase);
    foreach (agents[i]) agents[i].monitor.ap.connect(scoreboard.imp);
  endfunction

endclass

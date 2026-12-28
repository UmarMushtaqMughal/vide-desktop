class alu_base_test extends uvm_test;

  alu_env      env;
  int unsigned count = 20;

  `uvm_component_utils(alu_base_test)

  function new(string name, uvm_component parent);
    super.new(name, parent);
  endfunction

  virtual function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    env = alu_env::type_id::create("env", this);
  endfunction

  virtual task run_phase(uvm_phase phase);
    alu_random_seq seq = alu_random_seq::type_id::create("seq");
    phase.raise_objection(this);
    seq.count = count;
    seq.start(env.agents[0].sequencer);
    #50ns;
    phase.drop_objection(this);
  endtask

endclass

class alu_smoke_test extends alu_base_test;
  `uvm_component_utils(alu_smoke_test)
  function new(string name, uvm_component parent);
    super.new(name, parent);
    count = 10;
  endfunction
endclass

class alu_random_test extends alu_base_test;
  `uvm_component_utils(alu_random_test)
  function new(string name, uvm_component parent);
    super.new(name, parent);
    count = 150;
  endfunction
endclass

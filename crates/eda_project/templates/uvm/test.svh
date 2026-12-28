class {{name}}_test extends uvm_test;

  {{name}}_env env;

  `uvm_component_utils({{name}}_test)

  function new(string name = "{{name}}_test", uvm_component parent = null);
    super.new(name, parent);
  endfunction

  function void build_phase(uvm_phase phase);
    super.build_phase(phase);
    env = {{name}}_env::type_id::create("env", this);
  endfunction

  task run_phase(uvm_phase phase);
    {{name}}_sequence additions = {{name}}_sequence::type_id::create("additions");
    phase.raise_objection(this);
    additions.start(env.agent.sequencer);
    // The last sum is still on its way.
    #100ns;
    phase.drop_objection(this);
  endtask

endclass

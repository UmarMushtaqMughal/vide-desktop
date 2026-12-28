// Random additions.
class {{name}}_sequence extends uvm_sequence #({{name}}_item);

  int unsigned count = 100;

  `uvm_object_utils({{name}}_sequence)

  function new(string name = "{{name}}_sequence");
    super.new(name);
  endfunction

  task body();
    repeat (count) begin
      req = {{name}}_item::type_id::create("req");
      start_item(req);
      if (!req.randomize()) `uvm_error("SEQ", "randomize failed")
      finish_item(req);
    end
  endtask

endclass

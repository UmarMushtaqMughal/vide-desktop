class alu_random_seq extends uvm_sequence #(alu_item);

  int unsigned count = 20;

  `uvm_object_utils(alu_random_seq)

  function new(string name = "alu_random_seq");
    super.new(name);
  endfunction

  virtual task body();
    `uvm_info("SEQ", $sformatf("sending %0d items", count), UVM_LOW)
    repeat (count) begin
      alu_item item = alu_item::type_id::create("item");
      start_item(item);
      if (!item.randomize()) `uvm_fatal("RAND", "randomize() failed")
      finish_item(item);
    end
  endtask

endclass

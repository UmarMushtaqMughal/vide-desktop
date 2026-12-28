// One addition: the numbers, and the sum the design gave.
class {{name}}_item extends uvm_sequence_item;

  rand bit [7:0] a;
  rand bit [7:0] b;
  bit      [8:0] sum;

  `uvm_object_utils({{name}}_item)

  function new(string name = "{{name}}_item");
    super.new(name);
  endfunction

  function string convert2string();
    return $sformatf("%0d + %0d = %0d", a, b, sum);
  endfunction

endclass

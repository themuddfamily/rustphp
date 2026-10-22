<?php
$a = <<<EOT
Hello $name
  {$obj->x} and ${y}
EOT;
$b = <<<"QUOTED"
    indented $x
      more
    QUOTED;
$c = <<<'NOW'
raw $not {$interpolated}
NOW;
$d = <<<EOT
EOT;
$e = foo(<<<A
    one
    A, <<<B
    two
    B);
$f = <<<EOT
  EOTX is not the end
  neither is xEOT
  EOT . 'after';
$g = [<<<X
  a
  X => 1];
$h = <<<   SPACED
x
SPACED;

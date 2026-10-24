<?php
$s = "a $b {$c->d} ${e} {$f['g']} $h[0] $i->j \n\t\x41\u{1F600}\101";
$t = <<<EOT
  x $y
    z
  EOT;
$u = <<<'N'
 raw $x
 N;
$v = `ls $dir`;
$w = 'it\'s \\ ok';
$x = b"bin";

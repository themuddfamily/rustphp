<?php
$s = 'single \' quoted \\ string';
$d = "plain double \" quoted \n\t\$x";
$i = "Hello $name, you are $user->age years and $user?->nick; item $arr[0] $arr[-1] $arr[key] $arr[$k] $arr[0x1F]";
$j = "braces {$obj->prop['k']->m()} and ${var} and ${arr['x']} and ${expr . 'y'} $ alone {$a}{$b}";
$k = "chain $a->b->c, not a property: $a-> and $a->1 done";
$e = "escaped \{$a} \$b {\$c} end";
$b1 = b'binary';
$b2 = b"binary $x";
$cmd = `ls -la $dir {$opts}`;
$u = "unicode: héllo $wörld ✓";
$n = "nested { braces } and {$a[1]["x"]}";

<?php
$y = clone $x;
$z = clone($x, ['a' => 1]);
$w = clone(...);
exit;
exit();
exit(1);
die('x');
$e = exit(...);

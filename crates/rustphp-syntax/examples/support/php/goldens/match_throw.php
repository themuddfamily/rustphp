<?php
echo match (true) { $a > 1, $a < -1 => 'big', default => 'small', };
$v = $x ?? throw new Exception();
$f = fn() => throw $e;

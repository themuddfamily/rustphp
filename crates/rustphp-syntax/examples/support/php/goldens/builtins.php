<?php
isset($a, $b['c']); empty($d); eval('1;'); include 'a.php'; include_once 'b.php'; require 'c.php'; require_once __DIR__ . '/d.php'; print 'x';
$a::$b; $a::C; A::{$name}; A::class; static::$c[0](); $$x; ${'y'};
new $cls; new $obj->cls['x']; new (trim($c)); new static::$map[static::class]($m);

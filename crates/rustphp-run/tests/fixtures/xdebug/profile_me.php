<?php
function fib(int $n): int { return $n < 2 ? $n : fib($n - 1) + fib($n - 2); }
class Greeter { public function greet(string $n): string { return str_repeat("Hello $n ", 3); } }
$g = new Greeter();
for ($i = 0; $i < 3; $i++) { echo strlen($g->greet("x")), "\n"; }
echo fib(15), "\n";

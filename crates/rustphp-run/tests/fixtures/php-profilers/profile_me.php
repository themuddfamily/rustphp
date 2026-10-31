<?php
// Small deterministic workload for recording profiler fixtures.
namespace App;

function fib(int $n): int { return $n < 2 ? $n : fib($n - 1) + fib($n - 2); }

class Greeter {
    private array $greetings = [];
    public function greet(string $name): string {
        $line = str_repeat('-', 8) . " hello, $name";
        $this->greetings[] = $line;
        return $line;
    }
    public function count(): int { return count($this->greetings); }
}

function work(): int {
    $g = new Greeter();
    foreach (['ada', 'grace', 'linus'] as $name) { $g->greet($name); }
    usleep(2000);
    return fib(15) + $g->count();
}

echo work(), "\n";

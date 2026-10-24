<?php
namespace App;

function needs(int $a, int $b, int $c = 0): int
{
    return $a + $b + $c;
}

function nothing(): void
{
}

function stop(): never
{
    return;
}

function forgets(): int
{
    $x = 1;
}

function throws(): int
{
    throw new \LogicException('no');
}

class Service
{
    public function __construct(private int $port)
    {
    }

    public function run(string $name): void
    {
    }

    public function call(): int
    {
        needs(1);
        needs(1, 2);
        needs(...[1, 2]);
        $x = nothing();
        $s = new Service();
        $this->run();
        return $this->port + $x;
    }
}

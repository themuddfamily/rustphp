<?php
namespace App;

final class Calc
{
    public function add(int $a, int $b): int
    {
        return $a + $b;
    }

    public function div(int $a, int $b): float
    {
        if ($b === 0) {
            throw new \DivisionByZeroError('div by zero');
        }
        return $a / $b;
    }
}

<?php
namespace App;

final class Calc
{
    public function add(int $a, int $b): int
    {
        return $a + $b;
    }

    public function isPositive(int $a): bool
    {
        return $a > 0;
    }
}

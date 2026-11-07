<?php

declare(strict_types=1);

namespace App;

class Calc
{
    public function add(int $a, int $b): int
    {
        return $a + $b;
    }

    public function isPositive(int $n): bool
    {
        return $n > 0;
    }

    public function untested(int $n): int
    {
        return -$n;
    }
}

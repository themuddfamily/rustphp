<?php

declare(strict_types=1);

namespace App;

class Calc
{
    public function add(int $a, int $b): int
    {
        return $a + $b;
    }

    public function div(int $a, int $b): int
    {
        return intdiv($a, $b);
    }
}

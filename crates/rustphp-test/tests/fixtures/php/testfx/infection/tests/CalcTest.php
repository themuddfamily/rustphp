<?php

declare(strict_types=1);

namespace Tests;

use App\Calc;
use PHPUnit\Framework\TestCase;

final class CalcTest extends TestCase
{
    public function testAdd(): void
    {
        $this->assertSame(5, (new Calc())->add(2, 3));
    }

    public function testIsPositive(): void
    {
        $this->assertTrue((new Calc())->isPositive(5));
    }
}

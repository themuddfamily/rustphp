<?php

declare(strict_types=1);

namespace Tests\Unit;

use App\Calc;
use Codeception\Test\Unit;

final class CalcTest extends Unit
{
    public function testAddPasses(): void
    {
        $this->assertSame(4, (new Calc())->add(2, 2));
    }

    public function testAddFails(): void
    {
        $this->assertSame(5, (new Calc())->add(2, 2));
    }

    public function testSkipped(): void
    {
        $this->markTestSkipped('not today');
    }
}

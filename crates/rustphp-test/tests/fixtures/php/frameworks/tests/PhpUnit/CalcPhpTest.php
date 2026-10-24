<?php
namespace Tests\PhpUnit;

use App\Calc;
use PHPUnit\Framework\TestCase;

final class CalcPhpTest extends TestCase
{
    public function testAdd(): void
    {
        $this->assertSame(3, (new Calc())->add(1, 2));
    }

    public function testPositive(): void
    {
        $this->assertTrue((new Calc())->isPositive(2));
    }
}

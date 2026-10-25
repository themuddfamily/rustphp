<?php
namespace Tests\Unit;

use App\Calc;

final class CalcTest extends \Codeception\Test\Unit
{
    public function testPositive(): void
    {
        $this->assertTrue((new Calc())->isPositive(2));
    }
}

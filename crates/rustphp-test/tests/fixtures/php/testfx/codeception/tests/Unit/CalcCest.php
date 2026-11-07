<?php

declare(strict_types=1);

namespace Tests\Unit;

use App\Calc;
use Tests\Support\UnitTester;

final class CalcCest
{
    public function addsNumbers(UnitTester $I): void
    {
        $I->assertSame(3, (new Calc())->add(1, 2));
    }

    public function divisionByZeroErrors(UnitTester $I): void
    {
        (new Calc())->div(1, 0);
    }

    public function failsOnPurpose(UnitTester $I): void
    {
        $I->assertSame(1, (new Calc())->add(1, 1));
    }
}

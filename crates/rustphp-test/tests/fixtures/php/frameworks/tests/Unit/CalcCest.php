<?php
namespace Tests\Unit;

use App\Calc;
use Tests\Support\UnitTester;

final class CalcCest
{
    public function addsNumbers(UnitTester $I): void
    {
        $I->assertSame(3, (new Calc())->add(1, 2));
    }

    public function failsOnPurpose(UnitTester $I): void
    {
        $I->assertSame(5, (new Calc())->add(1, 2));
    }

    /**
     * @skip not today
     */
    public function skipped(UnitTester $I): void
    {
    }
}

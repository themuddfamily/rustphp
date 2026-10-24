<?php
namespace Tests\Unit;

use App\Calc;
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\Attributes\Group;
use PHPUnit\Framework\TestCase;

final class CalcTest extends TestCase
{
    public function testAddPasses(): void
    {
        $this->assertSame(3, (new Calc)->add(1, 2));
    }

    #[Group('slow')]
    public function testAddFails(): void
    {
        $this->assertSame(4, (new Calc)->add(1, 2));
    }

    public function testSkipped(): void
    {
        $this->markTestSkipped('not today');
    }

    public function testError(): void
    {
        (new Calc)->div(1, 0);
    }

    public static function sums(): array
    {
        return ['one plus one' => [1, 1, 2], 'two plus two' => [2, 2, 5]];
    }

    #[DataProvider('sums')]
    public function testSums(int $a, int $b, int $sum): void
    {
        $this->assertSame($sum, (new Calc)->add($a, $b));
    }
}

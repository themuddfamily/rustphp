<?php
namespace App;

use App\Contracts\Used;
use App\Contracts\Unused;
use App\Contracts\Documented;
use App\Contracts\{Grouped, NotGrouped};
use function App\helpers\unused_function;

/**
 * @see Documented
 */
class Holder implements Used, Grouped
{
    private int $count = 0;
    private int $never = 0;
    private const LIMIT = 10;
    private const UNUSED = 1;

    public function total(int $base, int $ignored): int
    {
        $tmp = 5;
        $sum = $base + $this->count + self::LIMIT;
        $callback = function () use ($sum, $tmp) {
            return $sum;
        };
        return $callback() + $this->helper();
    }

    private function helper(): int
    {
        return 1;
    }

    private function orphan(int $unusedParam): int
    {
        return 0;
    }

    private function viaString(): void
    {
    }

    public function callables(): array
    {
        return [[$this, 'viaString']];
    }
}

function free(int $used, int $_ignoredByConvention, int $unused): int
{
    return $used;
}

namespace App\Contracts;

interface Used
{
}
interface Grouped
{
}

trait Schedules
{
    public function run(): void
    {
        self::schedule();
    }
}

final class UsesTrait
{
    use Schedules;

    private static function schedule(): void
    {
    }
}

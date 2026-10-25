<?php
// enable: PhpAssignmentInConditionInspection, PhpLooseComparisonInspection
namespace App;

enum Status
{
    case Active;
    case Paused;
    case Closed;
}

class Flow
{
    public static function create(): void
    {
        echo $this->value;
    }

    public function check(int $a, Status $status): string
    {
        if ($a = 2) {
            echo 'assigned';
        }
        if ($a == 3) {
            echo 'loose';
        }
        echo $a / 0;
        echo $a % (0);
        echo intdiv($a, 0);
        new Flow();
        printf('%s and %d', 'one');
        echo sprintf('%1$s %1$s %2$s', 'a', 'b');
        echo sprintf('100%%');
        $label = match ($status) {
            Status::Active => 'on',
            Status::Paused => 'wait',
        };
        $all = match ($status) {
            Status::Active, Status::Paused => 'x',
            Status::Closed => 'y',
        };
        return $label . $all;
        echo 'unreachable';
    }

    public function loop(array $items): int
    {
        foreach ($items as $item) {
            if ($item) {
                continue;
                echo 'never';
            }
        }
        throw new \RuntimeException('x');
    }
}

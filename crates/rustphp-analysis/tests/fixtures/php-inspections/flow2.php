<?php
namespace App;

enum Level: int
{
    case Low = 1;
    case High = 2;
}

function iterate(int $count, array $rows, mixed $any): int
{
    foreach ($count as $value) {
        echo $value;
    }
    foreach ($rows as $key => $row) {
        $row = 0;
        echo $key;
    }
    foreach ($any as $item) {
        echo $item;
    }
    $total = 0;
    switch ($count) {
        case 1:
            $total += 1;
        case 2:
            $total += 2;
            // no break
        case 3:
            $total += 3;
            break;
        default:
            $total += 4;
    }
    return $total;
}

function forever(int $n): int
{
    return forever($n + 1);
}

function stops(int $n): int
{
    if ($n > 0) {
        return $n;
    }
    return stops($n + 1);
}

function precedence(?string $a, bool $flag): string
{
    $x = $flag ? $a : 'x' ?? 'y';
    $y = $a ?? 'z' ?: 'w';
    $z = ($a ?? 'z') ?: 'w';
    return $x . $y . $z;
}

function compare(int $n, string $s, Level $level): bool
{
    if ($n === 'one') {
        return true;
    }
    if ($s === $n) {
        return true;
    }
    $copy = match ($level) {
        Level::Low => 'low',
        Level::High => 'high',
    };
    match ($level) {
        Level::Low => 'low',
        default => 'other',
    };
    preg_match('/(unclosed/', $s);
    preg_match('/ok/i', $s);
    return $copy === 'low' && $n == 1;
}

function labels(): void
{
    goto done;
    echo 'skipped';
    done:
    goto missing;
}

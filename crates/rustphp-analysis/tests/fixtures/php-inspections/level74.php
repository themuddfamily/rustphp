<?php
// level: 7.4
namespace App\Level;

enum Suit
{
    case Hearts;
}

#[\Attribute]
class Legacy
{
    public readonly int $id;

    public function __construct(private int $value = 1)
    {
        $this->id = $value;
    }

    public function check(?Legacy $other, int|string $key): mixed
    {
        $result = match ($key) {
            1 => 'one',
            default => 'other',
        };
        $name = $other?->id;
        $found = str_contains('haystack', 'hay');
        $call = strlen(...);
        $fn = fn ($x) => $x * 2;
        $n = 1_000;
        try {
            $this->check(other: null, key: 1);
        } catch (\RuntimeException) {
        }
        return $result . $name . $found . $call . $fn . $n;
    }
}

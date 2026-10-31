<?php
// level: 8.0
namespace App\Gates;

trait Shared
{
    const LIMIT = 10;

    public static function build(): void
    {
    }
}

#[\AllowDynamicProperties]
class Service
{
    final const VERSION = '1';

    #[\Override]
    public function run((\Countable&\Traversable)|null $items, Service $next = new Service()): string
    {
        static $cache = compute();
        $name = $this::class;
        $constant = Service::{$name};
        $first = array_first([1, 2]);
        $valid = json_validate('{}');
        return $name . $constant . $first . $valid;
    }

    #[\Deprecated]
    public function old(): void
    {
    }
}

function compute(): int
{
    return 1;
}

function defaults($first = 1, $second, Service $third = null, $fourth): void
{
    $value = (real) $first;
    Shared::build();
    echo $value;
}

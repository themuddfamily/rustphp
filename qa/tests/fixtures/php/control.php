<?php
// Original source fixture: nullability, arrays, match, closures and comments.
function describe(?int $value): string {
    $render = static fn (int $item): string => "item:{$item}";
    return match ($value) {
        null => 'none',
        0 => 'zero',
        default => $render($value),
    };
}
$values = ['first' => 1, 'second' => null];
foreach ($values as $value) { echo describe($value); }

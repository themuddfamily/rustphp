<?php

function foo(int $a, ?string $b = null, ...$rest): ?array
{
    return null;
}
function bar(&$x)
{
    $x++;
}

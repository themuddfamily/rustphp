<?php

function f(int|string $a, A&B $b, ?Foo $c): int|false
{
    return strlen($a);
}

$obj = new Foo();
$result = $obj->method(1)->other();
$named = compute(value: 1, other: 2);

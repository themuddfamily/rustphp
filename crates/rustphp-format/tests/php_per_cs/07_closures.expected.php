<?php

$closure = function ($a, $b) use ($c) {
    return $a + $b + $c;
};
$short = fn($x) => $x * 2;
$static = static function () use (&$ref): void {
    $ref++;
};

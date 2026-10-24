<?php

$f = function ($a, $b) use ($c) {
    return $a + $b + $c;
};
$g = fn ($x) => $x * 2;
$h = static function () {
};
array_map(function ($x) {
    return $x;
}, $items);

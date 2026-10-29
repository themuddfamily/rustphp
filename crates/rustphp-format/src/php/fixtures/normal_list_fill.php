<?php
consume(
    'one', 'two', 'three', 'four', 'five', 'six', 'seven', 'eight', 'nine',
    // leading comment for ten
    'ten', 'eleven', 'twelve', 'thirteen', 'fourteen', 'fifteen',
);
$values = [
    'one', 'two', 'three', // trailing note
    'four', 'five', 'six', 'seven', 'eight', 'nine', 'ten',
];
function choose(
    string $first, string $second, string $third, string $fourth,
    int $fifth = 5, int $sixth = 6,
) {}

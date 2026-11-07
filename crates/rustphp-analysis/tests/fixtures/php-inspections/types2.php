<?php
namespace App;

/**
 * @template T of \Countable
 * @param T $value
 * @return T
 */
function keep(mixed $value): mixed
{
    return $value;
}

/**
 * @param array{id: int, name?: string} $row
 * @param non-empty-string $text
 * @param array<int, int> $list
 */
function shape(array $row, string $text, array $list): int
{
    echo $row['id'];
    echo $row['name'];
    echo $row['missing'];
    echo $text['key'];
    echo $text[0];
    $arr = ['a' => 1];
    echo $arr['b'];
    $list[[1]] = 2;
    $list[new \stdClass()] = 3;
    return $row['id'] + count($list);
}

function nullable(?int $maybe, int $sure): int
{
    keep('text');
    keep(new \ArrayObject());
    return $sure + nullable($maybe, $maybe);
}

function might(bool $flag): int
{
    if ($flag) {
        $value = 1;
    }
    return $value;
}

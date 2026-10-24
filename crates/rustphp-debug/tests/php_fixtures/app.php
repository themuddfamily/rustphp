<?php
class Point { public $x = 1; protected $tags = ['a', 'b']; private $label = "pt"; public static $count = 3; public ?Point $next = null; }

function inner(int $n): int
{
    $double = $n * 2;
    return $double + 1;
}

function compute($x)
{
    $arr = ['k' => [1, 2, ['deep' => true]], 'o' => new Point(), 's' => "héllo"];
    $big = range(1, 250);
    $y = inner($x);
    $total = 0;
    for ($i = 0; $i < 10; $i++) {
        $total += $i;
    }
    return $y + $total;
}

$result = compute(21);
echo "result=$result\n";
usleep(300000);
echo "finished\n";

<?php

function f()
{
    global $a,$b;
    static $c = 1;
    [$x,$y] = $arr;
    list($p, $q) = $arr;
    unset($x,$y);
}

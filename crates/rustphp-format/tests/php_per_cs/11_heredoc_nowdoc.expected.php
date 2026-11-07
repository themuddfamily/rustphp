<?php

function text()
{
    $a = <<<EOT
        Hello $name
        EOT;
    $b = <<<'EOT'
        raw
        EOT;
    return $a . $b;
}

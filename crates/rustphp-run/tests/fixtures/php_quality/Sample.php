<?php
namespace App;

class Sample {
    public function bad(int $a): string {
        $unused = 1;
        return $a;
    }

    public function Long_Name($x, $y, $z) {
        if ($x) { if ($y) { if ($z) { return 1; } } }
        return strlen(undefined_function());
    }
}

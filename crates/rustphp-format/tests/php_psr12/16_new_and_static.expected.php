<?php

$a = new Foo();
$b = new Foo();
$c = new class ($x) extends Bar {
    public function f()
    {
    }
};
$d = static::create();
$e = $a instanceof Foo;

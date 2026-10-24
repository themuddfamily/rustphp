<?php

interface Foo
{
    public function bar();
}
trait Baz
{
    public function qux()
    {
    }
}
abstract class A implements Foo
{
    use Baz;
    abstract protected function x();
    final public static function y()
    {
    }
}

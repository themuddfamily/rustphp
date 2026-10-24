<?php
namespace App;

interface Shape
{
    public function area(): float;
    public function name(): string;
}

abstract class Base implements Shape
{
    abstract protected function draw(): void;
    final public function id(): int
    {
        return 1;
    }
    public function name(): string
    {
        return 'base';
    }
}

class Circle extends Base
{
    public function area(): float
    {
        return 1.0;
    }
}

class Square extends Base
{
    public function area(): float
    {
        return 2.0;
    }
    protected function draw(): void
    {
    }
    public function id(): int
    {
        return 2;
    }
    protected function name(): string
    {
        return 'square';
    }
    public function size(): int
    {
        return 1;
    }
    public function size(): int
    {
        return 2;
    }
    #[\Override]
    public function invented(): void
    {
    }
    #[\Override]
    public function area2(): void
    {
    }
    public function promote(private int $x): void
    {
    }
}

final class Leaf
{
}

class Branch extends Leaf
{
}

enum Suit
{
    case Hearts;
    public int $bad = 0;
}

function make(): void
{
    new Shape();
    new Base();
    new Suit();
    new Circle();
}

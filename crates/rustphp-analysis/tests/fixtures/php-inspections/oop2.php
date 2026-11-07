<?php
namespace App;

interface HasId
{
    final public const PREFIX = 'id';
}

final class Point implements HasId
{
    public const PREFIX = 'pt';

    public function __construct(public readonly int $x, public readonly int $y)
    {
    }

    public function moved(int $dx): static
    {
        $this->x += $dx;
        return $this;
    }
}

enum Suit: string
{
    case Hearts = 'h';
    case Spades = 2;
    case Clubs;
}

trait Greets
{
    public function hello(): string
    {
        return 'hello';
    }
}

trait Waves
{
    public function hello(): string
    {
        return 'wave';
    }
}

class Greeter
{
    use Greets, Waves;
}

class Resolved
{
    use Greets, Waves {
        Greets::hello insteadof Waves;
        Waves::hello as wave;
    }
}

class Hooked
{
    public string $name {
        get => strtoupper($this->name);
        set(string $value) => $this->name = $value;
    }

    public private(set) int $count = 0;

    public(set) protected int $visible = 0;

    public function bump(): void
    {
        $this->count++;
    }
}

function change(Hooked $hooked, Point $point): void
{
    $hooked->count = 5;
    $point->x = 3;
}

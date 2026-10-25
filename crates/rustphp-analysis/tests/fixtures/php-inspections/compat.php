<?php
namespace App\Compat;

interface Shape
{
    public function area(): float;
}

final class Square implements Shape
{
    public int $side = 1;
    public ?Square $next = null;

    public function area(): float
    {
        return $this->side * $this->side;
    }

    public function label(): string
    {
        return [1, 2];
    }

    public function reset(): void
    {
        return null;
    }

    public function link(): void
    {
        $this->next = new Circle();
        $this->side = [];
        $this->side = '3';
    }
}

final class Circle
{
}

function describe(string $name, Square $square, int ...$sizes): string
{
    return $name;
}

function calls(Square $square, array $map): array
{
    describe([], $square);
    describe('ok', new Circle());
    describe('ok', $square, 1, 2, []);
    describe('ok', $square, 3);
    describe(name: 'named', square: new Circle());
    strlen([]);
    strlen(42);

    $map[[1]] = 1;
    $map[$square] = 2;
    $map['ok'] = 3;
    return $map;
}

class Base
{
    public function handle(Square $square, int $count = 0): Shape
    {
        return $square;
    }

    public function make(): static
    {
        return $this;
    }

    public static function create(): self
    {
        return new self();
    }
}

class Child extends Base
{
    public function handle(Square $square, int $count = 0, string $extra = ''): Square
    {
        return $square;
    }
}

class Narrower extends Base
{
    public function handle(Circle $square, int $count): Circle
    {
        return $square;
    }

    public function create(): self
    {
        return new self();
    }
}

class Untyped extends Base
{
    public function handle($square, $count = 0)
    {
        return $square;
    }
}

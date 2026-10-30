<?php
declare(strict_types=1);

namespace App\Clean;

use ArrayAccess;
use Countable;
use IteratorAggregate;
use Traversable;
use ArrayIterator;
use InvalidArgumentException;

/**
 * Idiomatic code that must not produce any problem.
 *
 * @template T
 * @implements ArrayAccess<int, T>
 */
final class Collection implements ArrayAccess, Countable, IteratorAggregate
{
    /** @var array<int, T> */
    private array $items;

    /** @param array<int, T> $items */
    public function __construct(array $items = [])
    {
        $this->items = $items;
    }

    public function offsetExists(mixed $offset): bool
    {
        return isset($this->items[$offset]);
    }

    public function offsetGet(mixed $offset): mixed
    {
        return $this->items[$offset] ?? throw new InvalidArgumentException((string) $offset);
    }

    public function offsetSet(mixed $offset, mixed $value): void
    {
        if ($offset === null) {
            $this->items[] = $value;
            return;
        }
        $this->items[$offset] = $value;
    }

    public function offsetUnset(mixed $offset): void
    {
        unset($this->items[$offset]);
    }

    public function count(): int
    {
        return count($this->items);
    }

    public function getIterator(): Traversable
    {
        return new ArrayIterator($this->items);
    }

    /** Map values while retaining the concrete collection class. */
    public function map(callable $fn): static
    {
        $out = [];
        foreach ($this->items as $key => $value) {
            $out[$key] = $fn($value, $key);
        }
        return new static($out);
    }

    public function first(): mixed
    {
        foreach ($this->items as $item) {
            return $item;
        }
        return null;
    }

    public static function times(int $n): self
    {
        $items = [];
        for ($i = 0; $i < $n; $i++) {
            $items[] = $i;
        }
        while (($next = array_shift($items)) !== null) {
            if ($next > 3) {
                break;
            }
        }
        return new self($items);
    }

    public function describe(): string
    {
        return sprintf('%d items: %s', count($this->items), implode(', ', array_map('strval', $this->items)));
    }

    public function __get(string $name): mixed
    {
        return $this->items[0] ?? null;
    }
}

function make(): Collection
{
    $c = new Collection([1, 2]);
    echo $c->whatever;
    $reference = &$c;
    return $reference;
}

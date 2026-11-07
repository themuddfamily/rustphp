<?php

class Repository
{
    public function find(int $id, ?string $name = null, string ...$tags): ?array
    {
        return null;
    }

    final public static function make(): static
    {
        return new static();
    }
}

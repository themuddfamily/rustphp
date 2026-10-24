<?php

function f(int|string $a, A&B $b): static|null
{
    return null;
}
class P
{
    public function __construct(private readonly int $x, protected ?string $y = null)
    {
    }
}

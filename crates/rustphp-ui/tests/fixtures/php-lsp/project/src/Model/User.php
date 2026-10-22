<?php

namespace App\Model;

class User
{
    public function __construct(private string $name)
    {
    }

    public function greet(string $greeting): string
    {
        return "$greeting, {$this->name}";
    }
}

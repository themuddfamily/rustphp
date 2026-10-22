<?php

declare(strict_types=1);

namespace Tiny;

use Psr\Log\LoggerInterface;

final class Greeter
{
    public function __construct(private readonly ?LoggerInterface $logger = null)
    {
    }

    public function greet(string $name): string
    {
        $this->logger?->info('greeting {name}', ['name' => $name]);
        return "Hello, {$name}!";
    }
}

<?php
// level: 8.4
namespace App\Legacy;

use reference-vendor\reference-ide\Deprecated;

function modern(string $value): string
{
    return $value;
}

#[Deprecated(reason: 'Use modern()', replacement: 'modern(%parametersList%)')]
function old(string $value): string
{
    return $value;
}

class Service
{
    public function current(int $n): int
    {
        return $n;
    }

    #[Deprecated(reason: 'Renamed', replacement: '%class%->current(%parametersList%)')]
    public function legacy(int $n): int
    {
        return $n;
    }

    #[\Deprecated(message: 'native attribute', since: '8.4')]
    public function native(): void
    {
    }

    /** @deprecated since 2.0, use current() */
    public function documented(): int
    {
        return 0;
    }
}

function useIt(Service $service): string
{
    $service->legacy(1);
    $service->native();
    $service->documented();
    return old('x');
}

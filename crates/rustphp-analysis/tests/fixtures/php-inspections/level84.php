<?php
// level: 8.4
namespace App\Deprecations;

class Plain
{
    public int $declared = 0;
}

#[\AllowDynamicProperties]
class Open
{
}

/**
 * @deprecated Use modern() instead.
 */
function legacy(): int
{
    return 1;
}

function modern(?string $text = null, string $other = null): int
{
    $plain = new Plain();
    $plain->declared = 1;
    $plain->dynamic = 2;
    $open = new Open();
    $open->anything = 3;
    $name = 'x';
    echo "Hello ${name}";
    echo "Hello {$name}";
    $converted = utf8_encode($name);
    $gone = create_function('$a', 'return $a;');
    return legacy() + strlen($converted . $gone . $text . $other);
}

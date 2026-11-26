<?php
namespace Fixture;
use @STUBNS@\Pure as SideEffectFree;

#[SideEffectFree]
function calculate(): int { return 42; }

class Calculator {
    #[\@STUBNS@\Pure]
    public static function compute(): int { return 1; }
}

#[\Fixture\Pure]
function mutates(): int { return 0; }

calculate();
Calculator::compute();
mutates();
missing();
$result = calculate();
echo Calculator::compute();

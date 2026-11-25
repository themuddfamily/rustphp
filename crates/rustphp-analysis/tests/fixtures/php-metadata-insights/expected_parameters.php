<?php
namespace Fixture;
use reference-vendor\reference-ide\ExpectedValues as Allowed;
const RED = 'red';
const GREEN = 'green';
function choose(#[Allowed(values: [RED, 'blue'])] string $color): void {}
class Bits {
    public const A = 1;
    public const B = 2;
    public static function set(#[Allowed(flags: [self::A, self::B])] int $flags): void {}
}
function exercise(): void {
    choose(RED);
    choose('blue');
    choose('other');
    choose(color: GREEN);
    choose(UNKNOWN_VALUE); // Unknown PHP expression must not be evaluated.
    Bits::set(Bits::A | Bits::B);
    Bits::set(0);
    Bits::set(4);
}

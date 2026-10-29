<?php
namespace Raw;
class Checked extends \Exception {}
class Plain {}
function raw(): void { throw (new Checked()); }
function caught(): void {
    try { throw new Checked(); } catch (Checked $caught) {}
}
/** @throws Checked */
function contractCaught(): void {
    try { throw new Checked(); } catch (Checked $caught) {}
}
function closures(): void {
    $closure = function () { throw new Checked(); };
    $arrow = fn () => throw new Checked();
    function nested(): void { throw new Checked(); }
}
function unknown(): void { throw new MissingException(); }
function dynamic(string $class): void { throw new $class(); }
function variable(Checked $error): void { throw $error; }
function invalid(): void { throw new Plain(); }
function unchecked(): void { throw new \RuntimeException(); }
function engine(): void { throw new \Error(); }
function cycleA(): void { cycleB(); }
function cycleB(): void { cycleA(); throw new Checked(); }
class Base {
    final public function inherited(): void { throw new Checked(); }
}
final class Worker extends Base {
    public static function load(): void { throw new Checked(); }
}

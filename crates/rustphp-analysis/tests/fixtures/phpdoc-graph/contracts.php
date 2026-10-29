<?php
namespace Domain;
class Checked extends \Exception {}
class Other extends \Exception {}
/** @throws Checked|\RuntimeException */
function leaf(): void { throw new Checked(); }
/** @throws \Error */
function engine(): void {}
class Base {
    /** @throws Checked */
    public function load(): void {}
    /** @throws Checked */
    public static function boot(): void {}
    /** @throws Checked */
    final public function stable(): void {}
    /** @throws Checked */
    protected function protectedLoad(): void {}
}
final class FinalChild extends Base {}
class OpenChild extends Base {}
final class Overrides extends Base {
    public function load(): void {}
    public static function boot(): void {}
}
trait Shared {
    /** @throws Checked */
    public static function shared(): void {}
}
final class UsesTrait { use Shared; }
final class Constructed {
    /** @throws Checked */
    public function __construct() {}
}

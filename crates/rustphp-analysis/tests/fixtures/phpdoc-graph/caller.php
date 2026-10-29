<?php
namespace Client;
use function Pipeline\second as dispatch;
function run(): void { dispatch(); }
function cyclic(): void { \Pipeline\cycleA(); }
function caught(): void { \Pipeline\caught(); }
/** @throws \Domain\Checked */
function documented(): void { dispatch(); }
function inherited(\Domain\FinalChild $inherited): void { $inherited->load(); }
function finalMethod(\Domain\OpenChild $fixed): void { $fixed->stable(); }
function staticTarget(): void { \Domain\Base::boot(); }
function inheritedStatic(): void { \Domain\FinalChild::boot(); }
function traitContract(): void { \Domain\UsesTrait::shared(); }
function construction(): void { new \Domain\Constructed(); }
function virtual(\Domain\OpenChild $virtual): void { $virtual->load(); }
function overridden(\Domain\Overrides $override): void { $override->load(); \Domain\Overrides::boot(); }
function inaccessible(\Domain\FinalChild $protected): void { $protected->protectedLoad(); }
function unknown($dynamic): void { $dynamic->load(); $dynamic::boot(); missing(); }
function callableValues(): void { $one = \Domain\leaf(...); $two = \Domain\Base::boot(...); }
final class Lexical extends \Domain\Base {
    public function parentDispatch(): void { parent::protectedLoad(); }
    public function selfDispatch(): void { self::boot(); }
    public function lateDispatch(): void { static::boot(); }
}
class OpenLexical extends \Domain\Base {
    public function uncertainLateDispatch(): void { static::boot(); }
}

<?php
// Contract: reference-vendor/reference-ide-attributes/src/ObjectShape.php (array $shape;
// function/method/parameter/property targets). Static data only; never executed.
namespace Shapes;
use reference-vendor\reference-ide\ObjectShape as Fields;
use Shapes\User as Person;
class User { public string $name; }
#[Fields(shape: ['age' => 'int', 'user' => '?Person', 'nested' => 'object{label:string, owner:Person}', 'items' => 'array{count:int}'])]
function fetch(): ?object {}
class Store {
    #[Fields(['title' => 'string'])] public object $row;
    #[Fields(['flag' => 'bool'])] public static object $staticRow;
    #[Fields(['methodKey' => 'string'])] public function get(): object {}
    public function consume(#[Fields(['input' => 'Person'])] object $argument) { $argument->input; }
}
class ForeignShape { public function __construct(array $shape) {} }
#[ForeignShape(['wrong' => 'int'])] function unrelated(): object {}
#[Fields(SHAPE_FROM_RUNTIME)] function dynamic(): object {}
/** @return object{documented:int} */
#[Fields(['ignored' => 'string'])] function documented(): object {}
class Nominal { public function run(): int {} }
#[Fields(['extra' => 'int'])] function nominal(): Nominal {}

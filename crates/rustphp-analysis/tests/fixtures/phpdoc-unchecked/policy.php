<?php
namespace App;
class Unchecked extends \Exception {}
class Child extends Unchecked {}
class Checked extends \Exception {}
/** @throws Child */
function leaf(): void { throw new Child(); }
function direct(): void { throw new Child(); }
function propagated(): void { leaf(); }
function caught(): void {
    try { leaf(); } catch (Unchecked $e) {}
}
function caughtChecked(): void {
    try { throw new Checked(); } catch (\Exception $e) {}
}
function checked(): void { throw new Checked(); }
function runtime(): void { throw new \RuntimeException(); }
/** @throws \Error */
function errorLeaf(): void { throw new \Error(); }
function propagatedError(): void { errorLeaf(); }

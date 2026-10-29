<?php
namespace Pipeline;
use function Domain\leaf as importedLeaf;
function first(): void { importedLeaf(); }
function second(): void { first(); }
function cycleA(): void { cycleB(); }
function cycleB(): void { cycleA(); second(); }
function caught(): void {
    try { second(); } catch (\Domain\Checked $caught) {}
}
function exceptionDoesNotCatchError(): void {
    try { \Domain\engine(); } catch (\Exception $caught) {}
}
function throwableCatchesError(): void {
    try { \Domain\engine(); } catch (\Throwable $caught) {}
}

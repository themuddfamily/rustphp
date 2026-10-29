<?php
namespace Bridge;
use function Raw\raw as imported;
function middle(): void { imported(); }
function caughtMiddle(): void {
    try { imported(); } catch (\Raw\Checked $caught) {}
}
function errorNotCaughtByException(): void {
    try { \Raw\engine(); } catch (\Exception $caught) {}
}

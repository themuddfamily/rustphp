<?php
namespace App;

/** Existing. */
function run(): void {
    leaf();
}

/** @throws Checked */
function documented(): void {
    leaf();
}

function caught(): void {
    try {
        leaf();
    } catch (Checked) {
    }
}

function dynamic(callable $fn): void {
    $fn();
}

function skipUnchecked(): void {
    unchecked();
}

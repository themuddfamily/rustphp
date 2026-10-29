<?php
namespace App;

class Checked extends \Exception {}

/** @throws Checked */
function leaf(): void {
    throw new Checked();
}

/** @throws \RuntimeException */
function unchecked(): void {
    throw new \RuntimeException();
}

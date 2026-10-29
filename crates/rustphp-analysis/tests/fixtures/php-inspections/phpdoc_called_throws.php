<?php
namespace CallDocs;

use Exception;

class Checked extends Exception {}

/** @throws Checked */
function leaf(): void {
    throw new Checked();
}

/** Existing description. */
function caller(): void {
    leaf();
}

/** @throws Checked */
function documentedCaller(): void {
    leaf();
}

function caughtCaller(): void {
    try {
        leaf();
    } catch (Checked) {
    }
}

function transitive(): void {
    caller();
}

function dynamic(callable $callback): void {
    $callback();
}

function cycleA(): void {
    cycleB();
}
function cycleB(): void {
    cycleA();
}

final class Reader {
    /** @throws Checked */
    private function load(): void {
        throw new Checked();
    }

    public function read(): void {
        $this->load();
    }

    /** @throws Checked */
    public function documented(): void {
        $this->load();
    }

    public function caught(): void {
        try {
            $this->load();
        } catch (Checked) {
        }
    }
}

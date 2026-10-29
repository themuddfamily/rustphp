<?php
namespace NestedDocs;

use Exception;

class Checked extends Exception {}

/** @throws Checked */
function origin(): void {
    throw new Checked();
}

function middle(): void {
    origin();
}

/** Another caller. */
function outer(): void {
    middle();
}

function caught(): void {
    try {
        middle();
    } catch (Checked) {
    }
}

function handledMiddle(): void {
    try {
        origin();
    } catch (Checked) {
    }
}

function safeOuter(): void {
    handledMiddle();
}

function cycleA(): void {
    cycleB();
}

function cycleB(): void {
    cycleA();
}

final class Worker {
    /** @throws Checked */
    private function source(): void {
        throw new Checked();
    }

    private function middle(): void {
        $this->source();
    }

    public function outer(): void {
        $this->middle();
    }

    public function caught(): void {
        try {
            $this->middle();
        } catch (Checked) {
        }
    }
}

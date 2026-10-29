<?php
#[First('alpha'), Second(values: [1, 2]), Third]
#[Fourth]
class Example {
    public function classify(#[Input, Validated] string $value): string {
        return match ($value) { 'alpha', 'beta' => 'first', 'gamma' => nested(1, 2), default => 'last' };
    }
}

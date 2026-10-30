<?php
namespace Quality;
$worker = new class (3) {
    public function __construct(private int $value) {}
    public function run(): int { return $this->value + 1; }
};
$result = (function (int $value): int { return $value * 2; })($worker->run());

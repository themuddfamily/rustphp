<?php
namespace Quality;

interface Named { public function name(): string; }
trait Labels { public function label(): string { return $this->name(); } }
final class User implements Named {
    use Labels;
    public function __construct(public readonly int $id, private string $name) {}
    public function name(): string { return $this->name; }
    public function withName(string $name): self { return new self($this->id, $name); }
}

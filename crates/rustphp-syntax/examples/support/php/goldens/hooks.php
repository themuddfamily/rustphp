<?php
class U {
    public private(set) string $name { get => strtoupper($this->name); set(string $v) { $this->name = $v; } }
    public protected(set) int $age;
    public string $full { final get { return 'x'; } }
    public function __construct(public string $p { get => $this->p; }) {}
}

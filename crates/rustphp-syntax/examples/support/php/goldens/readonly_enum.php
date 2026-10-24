<?php
final readonly class P { public function __construct(public int $a) {} }
enum Suit: string implements HasColor { case Hearts = 'H'; const Wild = self::Hearts; public function color(): string { return 'red'; } }
enum Pure { case A; }
interface I extends J, K { public function f(): void; }
trait T { abstract public function f(); public static $x = 1; }

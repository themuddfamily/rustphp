<?php
#[A(1), \B] #[C]
abstract class X extends Y implements I, J {
    use T, U { T::a insteadof U; b as protected c; d as e; }
    const int A = 1;
    final public const B = 2;
    public function __construct(public readonly int $x = 0, private(set) string $y = '', final protected int $z = 1) {}
    abstract protected static function &f(int|string ...$a): static;
    var $legacy;
}

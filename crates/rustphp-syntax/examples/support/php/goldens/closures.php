<?php
$f = function ($a) use ($b, &$c): int { return 1; };
$g = static fn&(int $x): int => $x * 2;
$h = #[Pure] static fn() => 1;
strlen(...);
$o->m(...);
A::s(...);

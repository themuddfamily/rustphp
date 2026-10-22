<?php
#[Route('/x', methods: ['GET']), Deprecated]
readonly class Point
{
    public function __construct(
        public private(set) int $x = 0,
        protected(set) PUBLIC(SET) string $y = '',
        #[SensitiveParameter] private ?Foo $foo = null,
    ) {}

    public string $name { get => $this->name; set(string $v) { $this->name = $v; } }
    public function readonly() { return new Foo()->bar(); }
}
$f = strlen(...);
$x = $obj?->a?->b();
$y = $a ?? $b ?? throw new Exception();
$z = match ($v) { 1, 2 => 'a', default => 'b' };
function f(int|string|null $a, A&B $b, (A&B)|null $c): never {}
$cb = fn(array &$arr, ...$rest) => [...$arr, ...$rest];
$q = \Foo\Bar::baz(namespace\local(), Foo\bar(), \strlen('x'));
enum extends;
$enum = enum_exists('X');
yield /* c */ from $g;
$obj->class; $obj->list; $obj?->function; Foo::class; Foo::new;
$casts = [(int) $a, (integer)$a, (bool)$a, (boolean)$a, (float)$a, (double)$a, (real)$a,
    (string)$a, (binary)$a, (array)$a, (object)$a, (unset)$a, ( int )$a, (	STRING	)$a, (notacast)$a];
$amp = $a & $b; $amp2 = $a & /* c */ $b; $amp3 = $a & 1; $amp4 = $a && $b; f(&...$x);

<?php
declare(strict_types=1);

namespace App\Http\Controllers;

use Illuminate\Http\Request;
use function strlen, array_map;
use const PHP_EOL;
use App\Models\{User, Post as BlogPost};

/**
 * A controller.
 */
#[Attribute(Attribute::TARGET_CLASS)]
final class UserController extends Controller implements \JsonSerializable, Countable
{
    use HasFactory, Notifiable { HasFactory::make insteadof Notifiable; notify as protected; }

    public const int VERSION = 3;
    private static ?self $instance = null;
    protected array $items = [];
    var $legacy;

    public function __construct(private readonly Request $request, public int|string $id = 0) {}

    public static function index(Request $request): ?array
    {
        // line comment
        # hash comment
        /* block */
        $result = [];
        foreach ($this->items as $key => &$value) {
            if ($value instanceof User && !isset($result[$key])) {
                $result[$key] = $value?->name ?? 'anon';
            } elseif (empty($value) || $value === null) {
                continue;
            } else {
                break;
            }
        }
        unset($value);
        $fn = fn($x) => $x * 2;
        $closure = static function () use (&$result): void { global $config; static $n = 0; };
        $count = count($result) <=> 10;
        $x **= 2; $x ??= 3; $x .= 'a'; $x <<= 1; $x >>= 1; $x %= 2; $x ^= 1; $x |= 1; $x &= 1;
        $y = $x++ + --$x - $x-- * ++$x / 2 % 3;
        $z = $a !== $b && $c != $d || $e <> $f and $g or $h xor $i;
        $w = $a <= $b ? $c >= $d : ($e < $f ?: $g > $h);
        print @$undefined;
        echo $obj::CONSTANT, $obj::$static, $obj::method(...), new static(), clone $obj;
        list($a, [$b, $c]) = [1, [2, 3]];
        return match (true) {
            $count > 0, $count < -1 => $result,
            default => throw new \RuntimeException(__METHOD__ . __LINE__),
        };
    }
}

interface Shape { public function area(): float; }
trait Greets { abstract public function hello(); }
enum Suit: string implements HasColor
{
    case Hearts = 'H';
    case Spades = 'S';
}
enum Status { case Active; }

function &refgen(int ...$args): \Generator
{
    yield 1;
    yield $k => $v;
    yield from other();
    try { goto end; } catch (\TypeError | \ValueError $e) { } finally { }
    end:
    switch ($a) { case 1: break; default: }
    while (false): endwhile;
    for ($i = 0; $i < 1; $i++): endfor;
    foreach ([] as $v): endforeach;
    if (1): elseif (2): else: endif;
    switch (1): endswitch;
    declare(ticks=1): enddeclare;
    do { } while (0);
    include 'a.php'; include_once 'b.php'; require 'c.php'; require_once 'd.php';
    eval('1;'); exit(1); die;
    return __CLASS__ . __FUNCTION__ . __FILE__ . __DIR__ . __NAMESPACE__ . __TRAIT__;
}

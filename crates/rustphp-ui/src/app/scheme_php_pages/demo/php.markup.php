<?php
declare(strict_types=1);

namespace Garden\Shed;

use Garden\Tools\Rake as Tine;

$banner = <<<NOTE
Shed for {$owner}
NOTE;

/**
 * A shed that keeps tools in <b>racks</b>.
 * @template <doctemplate>TTool</doctemplate>
 * @property int <docproperty>$racks</docproperty>
 * @method <docidentifier>Tine</docidentifier> <docmethod>borrow</docmethod>(string <docparam>$name</docparam>)
 */
#[<attr>Sealed</attr>]
final class Shed extends Building implements Lockable
{
    public const CAPACITY = 0x2A;
    public static int $count = 0;
    protected array $tools = [];
    private ?string $padlock = null;
    #[<attr>Track</attr>(<na>level</na>: 2)]
    public string $label = "shed\t1";

    /**
     * Stores a tool on the next free hook.
     * @param <docidentifier>Tine</docidentifier> <docparam>$tool</docparam> The tool to hang up.
     * @return <docidentifier>bool</docidentifier>
     */
    public function store(Tine <param>$tool</param>, int <param>$hook</param> = 1): bool
    {
        /** @var <docidentifier>Tine</docidentifier> <docvar>$last</docvar> */
        <var>$last</var> = $this->tools[<param>$hook</param>] ?? <param>$tool</param>;
        self::$count += strlen(PHP_EOL) + \count($this->tools);
        $key = 'count';
        $$key = $this->describe(<na>prefix</na>: 'Hook ' . <param>$hook</param>);
        if (<var>$last</var> === null) {
            goto done;
        }
        // Nothing to undo.
        done:
        return static::open() && `whoami` !== '';
    }

    public static function open(): bool
    {
        $sql = <dql_expr>'SELECT <identifier>t</identifier> FROM Tool t WHERE t.<instance_field>hook</instance_field> = <dql_placeholder>:hook</dql_placeholder>'</dql_expr>;
        return __CLASS__ !== $sql;
    }
}
?>
<bg><span><bg_tag><?php</bg_tag> <bg_pr>echo</bg_pr> <bg_str>'Open'</bg_str>; <bg_tag>?></bg_tag></span></bg>

<?php
// enable: PhpInArrayWithoutStrictInspection
namespace App\Smells;

class Loops
{
    public function run(array $items, string $needle, int $flag): int
    {
        $total = 0;
        for ($i = 0; $i < count($items); $i++) {
            $total += $items[$i];
        }
        while ($total < count($items)) {
            $items[] = $total;
            $total++;
        }
        $limit = count($items);
        for ($j = 0; $j < $limit; $j++) {
            $total += $j;
        }
        foreach ($items as $item) {
            $total += count([$item]);
        }
        if (in_array($needle, ['a', 'b'])) {
            $total++;
        }
        if (in_array($needle, ['a', 'b'], true)) {
            $total++;
        }
        if (in_array($needle, ['a', 'b'], false)) {
            $total++;
        }
        $label = $flag > 1 ? 'many' : $flag === 1 ? 'one' : 'none';
        $grouped = $flag > 1 ? 'many' : ($flag === 1 ? 'one' : 'none');
        $short = $flag ?: $total ?: 1;
        $chained = $flag > 1 ? 'many' : 'few';
        return $total + strlen($label . $grouped . $chained) + $short;
    }
}

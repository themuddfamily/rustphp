<?php
namespace App\Docs;

class Vars
{
    public function run(array $rows, int $count): string
    {
        /** @var string $name */
        $name = 'fixed';
        /** @var int $count */
        $count = $count + 1;
        /** @var \App\Docs\Row $row */
        $row = $rows[0];
        /** @var int[] $ids */
        $ids = array_map('intval', $rows);
        /** @var \stdClass $object */
        $object = json_decode('{}');
        /** @var Vars $self */
        $self = new Vars();
        return $name . $count . $row->id . count($ids) . get_class($object) . get_class($self);
    }
}

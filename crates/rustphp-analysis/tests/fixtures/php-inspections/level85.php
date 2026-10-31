<?php
// level: 8.5
namespace App\Modern;

class _
{
}

class Store implements \Serializable
{
    public function serialize(): string
    {
        return '';
    }

    public function unserialize(string $data): void
    {
    }

    public function &reference(): void
    {
    }

    public function name(): string
    {
        $self = get_class();
        $parent = get_parent_class();
        return $self . $parent;
    }

    public function callbacks(): array
    {
        return array_map('self::name', ['x']);
    }
}

function convert(array $rows, string $dir): void
{
    foreach ($rows as $row) {
        switch ($row) {
            case 1:
                continue;
            default:
                break;
        }
    }
    $count = (integer) count($rows);
    $flag = (boolean) $count;
    $ratio = (double) $count;
    $bytes = (binary) $dir;
    $listing = `ls -la $dir`;
    $fine = (int) $count;
    $first = array_first($rows);
    $valid = json_validate('{}');
    $piped = $dir |> strtoupper(...);
    echo $flag, $ratio, $bytes, $listing, $fine, $first, $valid, $piped;
}

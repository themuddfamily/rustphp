<?php

namespace App\Domain;

use App\Infrastructure\Database;

class Order
{
    public function totals(Database $db): array
    {
        $lines = array();
        foreach ($db->rows() as $row) {
            $lines[] = $row;
        }
        return $lines;
    }

    public function first(Database $db) : string
    {
        return $db->rows()[0] ?? null;
    }
}

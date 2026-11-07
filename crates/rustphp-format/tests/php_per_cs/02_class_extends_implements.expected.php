<?php

namespace App;

class Child extends Base implements \ArrayAccess, \Countable
{
    use FirstTrait;
    use SecondTrait;

    public const VERSION = 1;
    private ?int $count = null;

    public function count(): int
    {
        return $this->count ?? 0;
    }
}

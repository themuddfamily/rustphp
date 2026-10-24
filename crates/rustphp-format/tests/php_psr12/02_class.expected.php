<?php

namespace App\Models;

use Foo\Bar;

class User extends Model implements Countable
{
    public const A = 1;
    public $name;
    protected static $count = 0;
    public function __construct($name)
    {
        $this->name = $name;
    }
    public function count(): int
    {
        return self::$count;
    }
}

<?php
namespace App;

class Base
{
    public function instance(): int
    {
        return 1;
    }

    public static function create(): static
    {
        return new static();
    }
}

class Child extends Base
{
    public function viaThis(): int
    {
        return $this->instance() + self::instance() + parent::instance() + Base::instance();
    }

    public static function viaStatic(): int
    {
        return Base::instance();
    }

    public function viaInstance(): Base
    {
        return $this->create();
    }
}

class Unrelated
{
    public function run(Base $base): int
    {
        $copy = $base->create();
        return Base::instance() + $copy->instance();
    }
}

function helper(Base $base): int
{
    return Base::instance() + Base::create()->instance() + $base->create(...)()->instance();
}

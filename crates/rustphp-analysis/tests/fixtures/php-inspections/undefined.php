<?php
namespace App;

use App\Models\User;

class Repository
{
    private array $items = [];

    public function find(int $id): ?User
    {
        $user = new User();
        $user->save();
        $user->missingMethod();
        echo $user->name;
        echo $user->nickname;
        $other = new Missing\Thing();
        $case = new user();
        helper($id);
        undefined_helper($id);
        echo strlen('x');
        echo APP_VERSION;
        echo UNDEFINED_CONSTANT;
        if (function_exists('optional_helper')) {
            optional_helper();
        }
        if (defined('MAYBE')) {
            echo MAYBE;
        }
        return $user ?? $ghost;
    }

    public function scope(array $rows): int
    {
        $total = 0;
        foreach ($rows as $key => $row) {
            $total += $row;
        }
        preg_match('/x/', 'x', $matches);
        list($a, $b) = [1, 2];
        try {
            $total += $a + $b + count($matches);
        } catch (\RuntimeException $e) {
            return 0;
        }
        static $calls = 0;
        $fn = function () use ($total) {
            return $total;
        };
        $arrow = fn ($x) => $x + $total;
        return $total + $calls + $fn() + $arrow(1) + $undefinedVar + $this->items[0];
    }
}

namespace App\Models;

class User
{
    public string $name = '';
    public function save(): bool
    {
        return true;
    }
}

namespace App;

const APP_VERSION = '1.0';

function helper(int $id): int
{
    return $id;
}

abstract class Queue
{
    public string $label {
        set {
            $this->label = strtoupper($value);
        }
    }

    public function dispatch(): void
    {
        $this->push('job');
    }
}

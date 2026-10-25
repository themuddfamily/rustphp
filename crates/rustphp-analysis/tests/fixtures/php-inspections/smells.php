<?php
// enable: PhpInArrayWithoutStrictInspection
namespace App\Smells;

use App\Smells\Models\User;

class Service
{
    public function run(array $items, ?User $user): string
    {
        $name = (string) 'already';
        $count = (int) 42;
        $value = $this->find() ?? null;
        $other = new \App\Smells\Models\User();
        $kept = new \App\Smells\Other\Thing();
        if (isset($items['a']) && isset($items['b'])) {
            array_push($items, 'x');
        }
        for ($i = 0; $i < count($items); $i++) {
            echo $i;
        }
        if (in_array('a', $items)) {
            echo 'found';
        }
        $label = $user ? 'a' : $name ? 'b' : 'c';
        $short = $user ?: $name ?: 'c';
        if ($user === null) {
            return 'none';
        } else {
            echo 'present';
            $count++;
        }
        return ($name . $label . $short . $value . $count);
    }

    public function find(): ?string
    {
        return null;
    }
}

namespace App\Smells\Models;

class User
{
}

namespace App\Smells\Other;

class Thing
{
}

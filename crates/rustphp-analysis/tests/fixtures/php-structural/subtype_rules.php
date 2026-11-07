<?php

namespace App;

interface Persistable
{
}

class User implements Persistable
{
    public function save(): void
    {
    }
}

class Admin extends User
{
}

class Order implements Persistable
{
    public function save(): void
    {
    }
}

function run(User $user, Admin $admin, Order $order, Persistable $any, $unknown): void
{
    $user->save();
    $admin->save();
    $order->save();
    $any->save();
    $unknown->save();
    legacy($user, $admin);
    legacy($order);
    // noinspection StructuralSearchInspection
    $admin->save();
}

<?php
namespace Fixture;

class User { public function name(): string { return ''; } }

/** @param \Generator<int, User, string, bool> $rows */
function consume($rows): void {
    foreach ($rows as $key => $user) {
        $key;
        $user;
        $user->name();
    }
}

/** @param \Fake\Generator<int, User> $rows */
function unrelated($rows): void {
    foreach ($rows as $otherKey => $otherUser) {
        $otherKey;
        $otherUser;
    }
}

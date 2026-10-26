<?php
namespace Fixture;

class User { public function name(): string { return ''; } }

/** @param \Doctrine\Common\Collections\Collection<int, User> $rows */
function doctrineInterface($rows): void {
    foreach ($rows as $doctrineKey => $doctrineUser) {
        $doctrineKey;
        $doctrineUser;
    }
}

/** @param \Doctrine\Common\Collections\ArrayCollection<string, User> $rows */
function doctrineImplementation($rows): void {
    foreach ($rows as $arrayKey => $arrayUser) {
        $arrayKey;
        $arrayUser;
    }
}

/** @param \Illuminate\Support\Collection<string, User> $rows */
function laravelSupport($rows): void {
    foreach ($rows as $supportKey => $supportUser) {
        $supportKey;
        $supportUser;
    }
}

/** @param \Illuminate\Database\Eloquent\Collection<int, User> $rows */
function laravelEloquent($rows): void {
    foreach ($rows as $eloquentKey => $eloquentUser) {
        $eloquentKey;
        $eloquentUser;
    }
}

/** @param \Other\Collection<int, User> $rows */
function unrelated($rows): void {
    foreach ($rows as $unrelatedKey => $unrelatedUser) {
        $unrelatedKey;
        $unrelatedUser;
    }
}

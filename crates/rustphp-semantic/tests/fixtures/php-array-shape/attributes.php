<?php
namespace Fixture;
use reference-vendor\reference-ide\ArrayShape as Layout;

#[Layout(['id' => 'int', 'label?' => 'string'])]
function fetch(): array { return []; }

class Store {
    #[Layout(['title' => 'string', 'age?' => 'int'])]
    public array $row = [];

    #[Layout(['staticKey' => 'bool'])]
    public static array $staticRow = [];

    #[Layout(['methodKey' => 'string'])]
    public function get(): array { return []; }

    public function take(#[Layout(['input' => 'string'])] array $arg): void {
        $arg['input'];
    }
}

/** @return array{documented:int} */
#[Layout(['ignored' => 'string'])]
function documented(): array { return []; }

#[Layout(['dynamic' => makeType()])]
function unknownShape(): array { return []; }

#[ArrayShape(['wrongNamespace' => 'int'])]
function unrelatedAttribute(): array { return []; }

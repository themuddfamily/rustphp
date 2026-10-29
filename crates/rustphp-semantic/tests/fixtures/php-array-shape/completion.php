<?php
namespace Fixture;
use rustphp\rustphp\ArrayShape as Layout;

function configure(#[Layout(['id' => 'int', 'enabled?' => 'bool'])] array $values): void {}
function uncertain(#[Layout(['guessed' => resolveType()])] array $values): void {}
function unrelated(#[ArrayShape(['notImported' => 'string'])] array $values): void {}

class Settings {
    #[Layout(['title' => 'string', 'active?' => 'bool'])]
    public array $options = [];
}

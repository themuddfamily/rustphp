<?php
namespace Fixture;
use reference-vendor\reference-ide\Immutable as Frozen;

#[\Attribute]
class Immutable {}

class Sample {
    #[Frozen]
    public int $id = 1;
    #[\reference-vendor\reference-ide\Immutable]
    public string $title = '';
    #[\Fixture\Immutable]
    public int $mutable = 0;
    #[Frozen(Frozen::PRIVATE_WRITE_SCOPE)]
    public int $relaxed = 0;

    public function __construct() {
        $this->id = 2;
        $this->title = 'created';
    }

    public function change(): void {
        $this->id = 3;
        $this->title = 'changed';
        $this->mutable = 1;
        $this->relaxed = 1;
    }
}

$sample = new Sample();
$sample->id = 4;
$sample->title = 'outside';
$sample->mutable = 2;
$sample->relaxed = 2;

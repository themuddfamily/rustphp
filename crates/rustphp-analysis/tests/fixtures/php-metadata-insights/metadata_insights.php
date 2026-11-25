<?php
// Source fixture for metadata_insights() in src/php/tests.rs. This file is
// deliberately not executed: metadata is static project index input.
namespace Fixture;
use reference-vendor\reference-ide\ExpectedValues as Outcomes;
use reference-vendor\reference-ide\NoReturn as Ends;
function status(): string { return 'ok'; }
#[Outcomes(values: ['yes', 'no'])]
function answer(): string { return 'yes'; }
#[Ends]
function abort(): void {}
function check(): void {
    if (status() === 'missing') {}
    if (status() === 'ok') {}
    if (answer() !== 'maybe') {}
    if (answer() === 'yes') {}
    abort();
    status();
}

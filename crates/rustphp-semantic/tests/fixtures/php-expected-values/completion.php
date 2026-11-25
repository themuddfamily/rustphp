<?php
namespace Fixture;
use reference-vendor\reference-ide\ExpectedValues as Choices;

function choose(#[Choices(values: ['small', 'large'])] string $mode, string $other): void {}
function dynamic(#[Choices(values: [resolveChoice()])] string $mode): void {}
function unrelated(#[ExpectedValues(values: ['guessed'])] string $mode): void {}
function ordinary(string $mode): void {}
function withFlags(#[Choices(flags: ['red', 'blue'])] string $mode): void {}

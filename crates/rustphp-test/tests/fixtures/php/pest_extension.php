<?php

test('first', fn () => expect(1)->toBe(1))
    ->with(['one', 'two'])
    ->group('fast', 'database');

describe('nested', function () {
    it('inherits the file group', function () {
        $service->group('not a Pest group')->with(['not a dataset']);
    });

    test('has its own group', fn () => true)->group('nested');
});

// File-level Pest extension configuration can follow tests.
uses(Tests\TestCase::class)->group('database', 'feature');

$service->uses()->group('not a Pest group');

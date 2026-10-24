<?php
use App\Calc;

it('adds numbers', function () {
    expect((new Calc)->add(1, 1))->toBe(2);
});

test('fails on purpose', function () {
    expect((new Calc)->add(1, 1))->toBe(3);
});

describe('division', function () {
    it('divides', function () {
        expect((new Calc)->div(4, 2))->toBe(2.0);
    });
    it('is skipped')->skip('later');
});

it('sums with dataset', function (int $a, int $b) {
    expect((new Calc)->add($a, $b))->toBeGreaterThan(1);
})->with([[1, 1], [0, 0]]);

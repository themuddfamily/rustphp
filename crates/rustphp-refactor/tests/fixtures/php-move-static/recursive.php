<?php
final class FromCalculator
{
    public const BASE = 1;
    public static function total(int $number): int
    {
        if ($number === 0) {
            return self::BASE;
        }
        return self::total($number - 1) + $number;
    }
}
final class IntoCalculator {}
echo json_encode(FromCalculator::total(3));

<?php
// enable: PhpPsrNamingConventionInspection, PhpYodaConditionInspection, PhpMissingStrictTypesDeclarationInspection
namespace App\Wrong;

class bad_name
{
    const lowerCase = 1;
    const UPPER_CASE = 2;

    public function Snake_Case(): array
    {
        $list = array(1, 2, array(3));
        if (null === $list) {
            return [];
        };
        return $list;
    }

    public function test_something(): void
    {
    }
}

class Second
{
}
?>

<?php

use App\Calc;
use Behat\Behat\Context\Context;
use Behat\Step\Given;
use Behat\Step\Then;
use Behat\Step\When;

final class FeatureContext implements Context
{
    private int $value = 0;

    #[Given('I have the number :number')]
    public function iHaveTheNumber(int $number): void
    {
        $this->value = $number;
    }

    #[When('/^I add (\d+)$/')]
    public function iAdd(int $amount): void
    {
        $this->value = (new Calc())->add($this->value, $amount);
    }

    #[Then('the result should be :expected')]
    public function theResultShouldBe(int $expected): void
    {
        if ($this->value !== $expected) {
            throw new RuntimeException("Expected $expected, got {$this->value}");
        }
    }
}

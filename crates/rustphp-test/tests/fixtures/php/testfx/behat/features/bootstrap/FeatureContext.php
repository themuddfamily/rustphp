<?php

declare(strict_types=1);

use App\Calc;
use Behat\Behat\Context\Context;
use Behat\Step\Given;
use Behat\Step\Then;
use Behat\Step\When;

final class FeatureContext implements Context
{
    private int $result = 0;

    #[Given('I have a calculator')]
    public function iHaveACalculator(): void
    {
    }

    #[When('I add :a and :b')]
    public function iAdd(int $a, int $b): void
    {
        $this->result = (new Calc())->add($a, $b);
    }

    /**
     * @Then /^the result should be (\d+)$/
     */
    public function theResultShouldBe(int $expected): void
    {
        if ($this->result !== $expected) {
            throw new RuntimeException("expected $expected, got {$this->result}");
        }
    }
}

<?php

declare(strict_types=1);

use Behat\Behat\Context\Context;
use Behat\Step\Given;

final class CiContext implements Context
{
    #[Given('the CI profile is active')]
    public function theCiProfileIsActive(): void
    {
    }
}

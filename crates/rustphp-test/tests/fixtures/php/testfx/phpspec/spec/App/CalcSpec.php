<?php

declare(strict_types=1);

namespace spec\App;

use App\Calc;
use PhpSpec\ObjectBehavior;

class CalcSpec extends ObjectBehavior
{
    function it_is_initializable()
    {
        $this->shouldHaveType(Calc::class);
    }

    function it_adds_numbers()
    {
        $this->add(2, 3)->shouldReturn(5);
    }

    function it_fails_on_a_wrong_sum()
    {
        $this->add(2, 2)->shouldReturn(5);
    }

    function it_errors_on_division_by_zero()
    {
        $this->div(1, 0)->shouldReturn(0);
    }

    function it_is_pending()
    {
        throw new \PhpSpec\Exception\Example\PendingException();
    }
}

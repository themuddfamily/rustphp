<?php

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
        $this->add(1, 2)->shouldReturn(3);
    }

    function it_fails_on_purpose()
    {
        $this->add(1, 2)->shouldReturn(4);
    }

    function it_is_pending()
    {
    }
}

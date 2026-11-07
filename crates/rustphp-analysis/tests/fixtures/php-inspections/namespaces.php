<?php
namespace App\Names;

use App\Names\Known\Helper;
use App\Nowhere\Missing;
use function App\Nowhere\helper_function;

class Consumer
{
    public function run(): void
    {
        new \App\Names\Known\Helper();
        \App\Names\Known\Helper::make();
        new \App\Undeclared\Thing();
        new Known\Helper();
        new Helper();
        new Missing();
        helper_function();
        new \Vendor\Lib\Other();
        new \DateTimeImmutable();
    }
}

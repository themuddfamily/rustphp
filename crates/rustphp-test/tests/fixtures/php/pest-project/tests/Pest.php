<?php

uses(Tests\TestCase::class)->group('feature', 'shared')->in('Feature');
uses(Tests\TestCase::class)->in('Unit')->group('unit', 'shared');
uses(Tests\TestCase::class)->group('everywhere');
uses(Tests\TestCase::class)->group('unresolved')->in($dynamicPath);

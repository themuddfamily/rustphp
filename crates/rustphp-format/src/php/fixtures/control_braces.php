<?php
if ($a) if ($b) first(); else second();
if ($c)
    third();
elseif ($d) fourth();
else fifth();
for ($i = 0; $i < 2; $i++) work($i);
foreach ($values as $value) use_value($value);
while (ready()) work();
do work(); while (ready());
class C {
    public static function first() {}
    static protected function second() {}
    private static $value = 1;
}

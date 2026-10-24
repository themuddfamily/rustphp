<?php
if ($a) { } else if ($b) { } elseif ($c) { } else { }
while ($a) { $a--; }
do { } while (0);
for ($i = 0, $j = 1; $i < 10; $i++, $j++) {}
foreach ($a as $k => &$v) {}
switch ($x) { case 1: break; case 2; default: continue 2; }
declare(strict_types=1);
try { f(); } catch (A | B $e) { } catch (C) { } finally { g(); }
goto end;
end:
unset($a, $b);
static $s = 1, $t;
global $g, $$h;
return;

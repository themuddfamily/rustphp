<?php

switch ($expr) {
    case 0:
        echo 1;
        break;
    default:
        echo 2;
}
$r = match ($x) {
    1, 2 => "a",
    default => "b",
};
try {
    run();
} catch (FirstException | SecondException $e) {
    log($e);
} finally {
    done();
}

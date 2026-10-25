<?php

switch ($a) {
    case 1:
        foo();
        break;
    case 2:
    case 3:
        bar();
        break;
    default:
        baz();
}

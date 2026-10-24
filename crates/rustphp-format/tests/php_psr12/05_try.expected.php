<?php

try {
    foo();
} catch (FooException|BarException $e) {
    bar();
} finally {
    baz();
}

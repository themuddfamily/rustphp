<?php
namespace reference-ide_META {
    expectedArguments(\Fixture\ordinary(), 0, 'alpha', 'beta');
    expectedArguments(\Fixture\ordinary(), 1, 'wrong-index');
    expectedArguments(\Fixture\dynamic(), 0, resolveChoice());
}

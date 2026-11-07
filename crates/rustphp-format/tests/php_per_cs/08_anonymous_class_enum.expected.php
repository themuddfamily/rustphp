<?php

$instance = new class {
};
$other = new class ($arg) extends Base implements Contract {
    public function run()
    {
    }
};

enum Suit: string
{
    case Hearts = "H";
    case Spades = "S";
    const Wild = self::Spades;
}

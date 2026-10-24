<?php

enum Suit: string
{
    case Hearts = 'H';
    case Spades = 'S';
    public function color(): string
    {
        return match($this) {
            Suit::Hearts => 'Red',
            Suit::Spades => 'Black',
        };
    }
}

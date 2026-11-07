<?php

#[Attr1, Attr2(true)]
class Entity
{
    #[Column(type: "int")]
    public int $id;

    public function __construct(#[SensitiveParameter] string $secret)
    {
    }
}

<?php

#[Attribute]
class A
{
    #[Route('/path', methods:['GET'])]
    public function index(#[FromQuery] int $page)
    {
    }
}

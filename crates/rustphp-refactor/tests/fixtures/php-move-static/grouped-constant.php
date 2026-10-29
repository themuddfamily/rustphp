<?php
class FromValues
{
    public const OTHER = 2, VALUE = self::OTHER + 1;
}
class IntoValues {}
echo json_encode([FromValues::VALUE, FromValues::OTHER]);

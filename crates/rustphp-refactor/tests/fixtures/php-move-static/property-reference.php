<?php
class FromStore
{
    public static int $state = 2;
}
class IntoStore {}
$reference =& FromStore::$state;
FromStore::$state += 3;
echo json_encode([$reference, FromStore::$state]);

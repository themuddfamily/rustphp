<?php
// composer: {"require": {"php": "^8.1", "ext-intl": "*"}, "require-dev": {"ext-xml": "*"}}
namespace App\Composer;

class Text
{
    public function run(string $value): string
    {
        $length = mb_strlen($value);
        $upper = mb_strtoupper($value);
        $json = json_encode([$length, $upper]);
        $trimmed = trim((string) $json);
        return $trimmed . curl_version()['version'];
    }
}

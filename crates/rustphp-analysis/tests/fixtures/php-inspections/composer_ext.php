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
        $hash = hash('sha256', (string) $json);
        $formatter = new \NumberFormatter('en', \NumberFormatter::DECIMAL);
        $dom = new \DOMDocument();
        $image = imagecreate(1, 1);
        return $hash . $formatter->format(1) . $dom->saveXML() . get_class($image);
    }
}

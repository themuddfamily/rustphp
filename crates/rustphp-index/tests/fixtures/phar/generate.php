<?php
// Regenerates the PHP-engine Phar fixtures of this directory:
//   php -d phar.readonly=0 generate.php && bzip2 -kc app-tar.phar > app-tbz.phar
// (the bzip2 whole-archive wrapper is produced with the bzip2 tool because the
// PHP build used for generation has no bz2 extension). Each archive prints
// "hello from <kind> phar" when run with `php app-<kind>.phar`.
chdir(__DIR__);
foreach ([["tar", Phar::TAR, Phar::NONE, "tar"], ["tgz", Phar::TAR, Phar::GZ, "tar.gz"], ["zip", Phar::ZIP, Phar::NONE, "zip"]] as [$n, $format, $compression, $ext]) {
    @unlink("build-$n.phar");
    @unlink("build-$n.phar.$ext");
    $phar = new Phar("build-$n.phar");
    $phar->addFromString("src/App/Hello.php", "<?php\nnamespace App;\nclass Hello { public function greet(): string { return \"hello from $n phar\"; } }\n");
    $phar->addFromString("bin/run.php", "<?php\nrequire __DIR__ . \"/../src/App/Hello.php\";\necho (new \\App\\Hello)->greet(), PHP_EOL;\n");
    $phar->setMetadata(["fixture" => $n]);
    $out = $phar->convertToExecutable($format, $compression);
    $out->setStub("<?php Phar::mapPhar(\"app-$n.phar\"); require \"phar://app-$n.phar/bin/run.php\"; __HALT_COMPILER();");
    $out->setAlias("app-$n.phar");
    unset($phar, $out);
    unlink("build-$n.phar");
    rename("build-$n.phar.$ext", "app-$n.phar");
}

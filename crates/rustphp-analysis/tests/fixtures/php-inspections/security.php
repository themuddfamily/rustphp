<?php
namespace App\Security;

class Unsafe
{
    private string $apiKey = 'sk_live_1234567890abcdef';
    private string $passwordField = 'password';
    const SECRET = 'changeme';

    public function run(string $code, string $file, string $data): void
    {
        eval($code);
        eval('return 1;');
        assert('1 === 1');
        $object = unserialize($data);
        $safe = unserialize($data, ['allowed_classes' => false]);
        exec("ls " . $file);
        exec('ls ' . escapeshellarg($file));
        shell_exec("cat $file");
        $out = `rm $file`;
        extract($_REQUEST);
        $query = "SELECT * FROM users WHERE id = " . $_GET['id'];
        $hash = md5($password);
        $token = mt_rand();
        $ch = curl_init();
        curl_setopt($ch, CURLOPT_SSL_VERIFYPEER, false);
        $client = ['verify' => false, 'password' => 'hunter22'];
        $password = 'correct horse';
        echo $object, $safe, $out, $query, $hash, $token, $client, $password;
    }
}

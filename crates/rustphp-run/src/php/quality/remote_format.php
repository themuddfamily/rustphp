// Invoked by the selected remote PHP interpreter. Source is stdin, never argv.
$command = json_decode($argv[1], true, 512, JSON_THROW_ON_ERROR);
$name = basename($argv[2]);
$allowWarnings = $argv[3] === 'phpcs';
$directory = sys_get_temp_dir() . '/rustphp-format-' . bin2hex(random_bytes(16));
if (!mkdir($directory, 0700)) { fwrite(STDERR, "Cannot stage remote PHP formatter\n"); exit(1); }
$file = $directory . '/' . ($name !== '' ? $name : 'file.php');
$process = null;
$cleanup = static function () use (&$process, $file, $directory) {
    if (is_resource($process)) { proc_terminate($process, 9); proc_close($process); }
    @unlink($file);
    @rmdir($directory);
};
register_shutdown_function($cleanup);
if (function_exists('pcntl_async_signals') && function_exists('pcntl_signal')) {
    pcntl_async_signals(true);
    foreach ([1, 15] as $signal) { pcntl_signal($signal, static function () { exit(130); }); }
}
try {
    $source = stream_get_contents(STDIN, 16777217);
    if ($source === false || strlen($source) > 16777216) { throw new RuntimeException('Remote formatter input exceeds 16 MiB'); }
    if (file_put_contents($file, $source) === false) { throw new RuntimeException('Cannot stage remote formatter input'); }
    foreach ($command as &$argument) { if ($argument === '__RUSTPHP_FORMAT_FILE__') { $argument = $file; } }
    unset($argument);
    // All tool chatter goes to stderr. Stdout belongs exclusively to the
    // formatted source, so warnings can never be inserted into the editor.
    // An empty, closed stdin pipe: PHP_CodeSniffer 4 reads a /dev/null stdin as source.
    $process = proc_open($command, [0 => ['pipe', 'r'], 1 => STDERR, 2 => STDERR], $pipes);
    if (!is_resource($process)) { throw new RuntimeException('Cannot start remote PHP formatter'); }
    fclose($pipes[0]);
    // Enforce the deadline on the remote host too: losing the SSH channel
    // must not leave a formatter and its private staging file indefinitely.
    $deadline = microtime(true) + max(1, (int) $argv[4]);
    do {
        $status = proc_get_status($process);
        if (!$status['running']) { break; }
        if (microtime(true) >= $deadline) { throw new RuntimeException('Remote PHP formatter timed out'); }
        usleep(20000);
    } while (true);
    $closed = proc_close($process);
    $process = null;
    $code = $status['exitcode'] >= 0 ? $status['exitcode'] : $closed;
    if ($code !== 0 && !($allowWarnings && $code >= 0 && $code <= 7)) { throw new RuntimeException('Remote PHP formatter failed (' . $code . ')'); }
    $formatted = file_get_contents($file, false, null, 0, 16777217);
    if ($formatted === false || strlen($formatted) > 16777216) { throw new RuntimeException('Remote formatter output exceeds 16 MiB'); }
    $offset = 0;
    while ($offset < strlen($formatted)) {
        $written = fwrite(STDOUT, substr($formatted, $offset));
        if ($written === false || $written === 0) { throw new RuntimeException('Cannot return remote formatted source'); }
        $offset += $written;
    }
} catch (Throwable $error) {
    fwrite(STDERR, $error->getMessage() . "\n");
    exit(1);
} finally {
    $cleanup();
}

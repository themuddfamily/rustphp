// RustPHP PHP console helper (PsySH / Laravel Tinker / plain eval backends).
// Evaluated with `php -r` from a base64 argument, so this file has no open tag.
//
// Protocol: JSON requests on stdin, one per line:
//   {"op":"exec","id":N,"code":"..."}        evaluate code in the session scope
//   {"op":"complete","id":N,"line":"...","cursor":C}
//   {"op":"vars","id":N}                     scope variables (name, type, value)
//   {"op":"exit"}
// Responses on stdout as lines prefixed with "##rustphp-php-console## ":
//   {"type":"ready","backend":"psysh"|"tinker"|"eval","version":"...","php":"..."}
//   {"type":"result","id":N,"ok":true|false}   (program output precedes it, unprefixed)
//   {"type":"completions","id":N,"items":["..."]}
//   {"type":"vars","id":N,"items":[{"name":"a","type":"int","value":"1"}]}
//   {"type":"error","message":"..."}
// Arguments: $argv[1] = this script (base64), $argv[2] = backend ("psysh" |
// "tinker" | "eval"), $argv[3] = project root, $argv[4] = PsySH phar path or "".
namespace RustPhpConsole;

const PREFIX = "##rustphp-php-console## ";

function send(array $message): void
{
    \fwrite(\STDOUT, "\n" . PREFIX . \json_encode($message, \JSON_INVALID_UTF8_SUBSTITUTE) . "\n");
    \fflush(\STDOUT);
}

function describe($value): string
{
    if (\is_object($value)) {
        return \get_class($value);
    }
    if (\is_array($value)) {
        return 'array(' . \count($value) . ')';
    }
    return \get_debug_type($value);
}

function preview($value): string
{
    try {
        if (\is_string($value)) {
            $text = \var_export($value, true);
        } elseif (\is_scalar($value) || $value === null) {
            $text = \json_encode($value);
        } elseif (\is_array($value)) {
            $text = \json_encode($value, \JSON_PARTIAL_OUTPUT_ON_ERROR | \JSON_INVALID_UTF8_SUBSTITUTE);
        } elseif ($value instanceof \Stringable) {
            $text = (string) $value;
        } else {
            $text = describe($value);
        }
    } catch (\Throwable $e) {
        $text = describe($value);
    }
    $text = (string) $text;
    return \mb_strlen($text) > 200 ? \mb_substr($text, 0, 200) . '…' : $text;
}

$backend = $argv[2] ?? 'eval';
$root = $argv[3] ?? \getcwd();
$phar = $argv[4] ?? '';
$loadedAutoload = false;
$autoload = \rtrim($root, '/\\') . '/vendor/autoload.php';
if (\is_file($autoload)) {
    try {
        require_once $autoload;
        $loadedAutoload = true;
    } catch (\Throwable $e) {
        send(['type' => 'error', 'message' => 'Autoloader failed: ' . $e->getMessage()]);
    }
}
if (!\class_exists(\Psy\Shell::class) && $phar !== '' && \is_file($phar)) {
    try {
        require_once 'phar://' . $phar . '/vendor/autoload.php';
    } catch (\Throwable $e) {
        send(['type' => 'error', 'message' => 'PsySH phar failed: ' . $e->getMessage()]);
    }
}

$shell = null;
$engine = null;
$scope = [];
$laravel = null;
$version = \PHP_VERSION;
if ($backend === 'tinker' || $backend === 'psysh') {
    if (\class_exists(\Psy\Shell::class)) {
        $options = [
            'usePcntl' => false,
            'colorMode' => \Psy\Configuration::COLOR_MODE_DISABLED,
            'updateCheck' => 'never',
            'useReadline' => false,
            'historyFile' => '/dev/null',
            'configFile' => \getenv('PSYSH_CONFIG') ?: null,
        ];
        $options = \array_filter($options, fn($v) => $v !== null);
        $config = new \Psy\Configuration($options);
        if ($backend === 'tinker' && \is_file($root . '/bootstrap/app.php')) {
            try {
                $laravel = require $root . '/bootstrap/app.php';
                if (\is_object($laravel) && \method_exists($laravel, 'make')) {
                    $kernel = $laravel->make(\Illuminate\Contracts\Console\Kernel::class);
                    $kernel->bootstrap();
                }
                if (\class_exists(\Laravel\Tinker\TinkerCaster::class)) {
                    $config->getPresenter()->addCasters([
                        \Illuminate\Support\Collection::class => \Laravel\Tinker\TinkerCaster::class . '::castCollection',
                        \Illuminate\Database\Eloquent\Model::class => \Laravel\Tinker\TinkerCaster::class . '::castModel',
                        \Illuminate\Foundation\Application::class => \Laravel\Tinker\TinkerCaster::class . '::castApplication',
                    ]);
                }
            } catch (\Throwable $e) {
                send(['type' => 'error', 'message' => 'Laravel bootstrap failed: ' . $e->getMessage()]);
                $laravel = null;
            }
        } else if ($backend === 'tinker') {
            send(['type' => 'error', 'message' => 'No bootstrap/app.php: running PsySH without Laravel']);
        }
        $shell = new \Psy\Shell($config);
        $shell->setOutput(new \Psy\Output\ShellOutput(\Psy\Output\ShellOutput::VERBOSITY_NORMAL, false));
        $shell->boot();
        if ($laravel !== null) {
            $shell->setScopeVariables(['app' => $laravel]);
        }
        $version = \Psy\Shell::VERSION;
        try {
            $reflection = new \ReflectionClass($shell);
            $init = $reflection->getMethod('initializeCompletionEngine');
            $init->setAccessible(true);
            $init->invoke($shell);
            $property = $reflection->getProperty('completionEngine');
            $property->setAccessible(true);
            $engine = $property->getValue($shell);
        } catch (\Throwable $e) {
            $engine = null;
        }
    } else {
        send(['type' => 'error', 'message' => 'PsySH is not installed (vendor/bin/psysh or the bundled phar); evaluating with eval()']);
        $backend = 'eval';
    }
}
send([
    'type' => 'ready',
    'backend' => $laravel !== null ? 'tinker' : ($shell !== null ? 'psysh' : 'eval'),
    'version' => $version,
    'php' => \PHP_VERSION,
    'autoload' => $loadedAutoload,
    'completion' => $engine !== null,
]);

/** Evaluates `$code` in the plain backend; `$__scope` persists between calls. */
function rustphp_eval(array &$__scope, string $__code)
{
    \extract($__scope);
    $__result = eval($__code);
    $__scope = \array_filter(\get_defined_vars(), fn($k) => !\str_starts_with($k, '__'), \ARRAY_FILTER_USE_KEY);
    return $__result;
}

/** Makes the final expression of plain input the return value (`1 + 2` → `return 1 + 2;`). */
function eval_code(string $code): string
{
    $trimmed = \rtrim($code);
    if ($trimmed === '') {
        return 'return null;';
    }
    $last = \substr($trimmed, -1);
    if ($last === ';' || $last === '}') {
        return $trimmed;
    }
    $cut = \strrpos($trimmed, ';');
    if ($cut === false) {
        return 'return ' . $trimmed . ';';
    }
    return \substr($trimmed, 0, $cut + 1) . ' return ' . \ltrim(\substr($trimmed, $cut + 1)) . ';';
}

while (($line = \fgets(\STDIN)) !== false) {
    $request = \json_decode($line, true);
    if (!\is_array($request)) {
        continue;
    }
    $op = $request['op'] ?? '';
    $id = $request['id'] ?? 0;
    if ($op === 'exit') {
        break;
    }
    if ($op === 'exec') {
        $code = (string) ($request['code'] ?? '');
        $ok = true;
        if ($shell !== null) {
            try {
                $result = $shell->execute($code, true);
                $shell->writeReturnValue($result);
            } catch (\Psy\Exception\BreakException $e) {
                send(['type' => 'result', 'id' => $id, 'ok' => true]);
                break;
            } catch (\Throwable $e) {
                $shell->writeException($e);
                $ok = false;
            }
        } else {
            try {
                $result = rustphp_eval($scope, eval_code($code));
                if ($result !== null) {
                    echo '=> ', preview($result), "\n";
                }
            } catch (\Throwable $e) {
                echo \get_class($e), ': ', $e->getMessage(), "\n";
                $ok = false;
            }
        }
        \fflush(\STDOUT);
        send(['type' => 'result', 'id' => $id, 'ok' => $ok]);
    } elseif ($op === 'complete') {
        $buffer = (string) ($request['line'] ?? '');
        $cursor = (int) ($request['cursor'] ?? \mb_strlen($buffer));
        $buffer = \mb_substr($buffer, 0, \max(0, $cursor));
        $items = [];
        if ($engine !== null) {
            try {
                $info = ['line_buffer' => $buffer, 'point' => \mb_strlen($buffer), 'end' => \mb_strlen($buffer)];
                $request = new \Psy\Completion\CompletionRequest($buffer, \mb_strlen($buffer), \Psy\Completion\CompletionRequest::MODE_TAB, $info);
                $items = \array_values(\array_filter($engine->getCompletions($request), fn($i) => \is_string($i) && $i !== ''));
            } catch (\Throwable $e) {
                $items = [];
            }
        } elseif ($shell === null) {
            // Plain backend: scope variables, functions and classes by prefix.
            if (\preg_match('/\$([A-Za-z_][A-Za-z0-9_]*)?$/', $buffer, $m)) {
                $prefix = $m[1] ?? '';
                foreach (\array_keys($scope) as $name) {
                    if (\str_starts_with($name, $prefix) && !\str_starts_with($name, '__')) {
                        $items[] = $name;
                    }
                }
            } elseif (\preg_match('/([A-Za-z_\\\\][A-Za-z0-9_\\\\]*)$/', $buffer, $m)) {
                $prefix = \strtolower($m[1]);
                foreach (\get_defined_functions()['internal'] as $name) {
                    if (\str_starts_with($name, $prefix)) {
                        $items[] = $name;
                    }
                }
                foreach (\get_declared_classes() as $name) {
                    if (\str_starts_with(\strtolower($name), $prefix)) {
                        $items[] = $name;
                    }
                }
                \sort($items);
            }
        }
        send(['type' => 'completions', 'id' => $id, 'items' => \array_slice($items, 0, 200)]);
    } elseif ($op === 'vars') {
        $vars = $shell !== null ? $shell->getScopeVariables(false) : $scope;
        $items = [];
        foreach ($vars as $name => $value) {
            if ($name === '_' || $name === '_e' || $name === '__out') {
                continue;
            }
            $items[] = ['name' => $name, 'type' => describe($value), 'value' => preview($value)];
        }
        send(['type' => 'vars', 'id' => $id, 'items' => $items]);
    }
}

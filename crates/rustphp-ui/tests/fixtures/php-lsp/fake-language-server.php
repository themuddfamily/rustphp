<?php
// A scripted LSP peer for RustPHP's language-server wiring tests: real stdio
// framing and capability negotiation, canned answers for the fixture
// document `index.php` (see php_lsp_fixtures.rs).
declare(strict_types=1);

$in = fopen('php://stdin', 'rb');
$out = fopen('php://stdout', 'wb');
$uri = null;

function send($out, array $message): void
{
    $json = json_encode($message, JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE);
    fwrite($out, 'Content-Length: ' . strlen($json) . "\r\n\r\n" . $json);
    fflush($out);
}
function lsp_pos(int $line, int $character): array
{
    return ['line' => $line, 'character' => $character];
}
function range_of(int $line, int $start, int $end): array
{
    return ['start' => lsp_pos($line, $start), 'end' => lsp_pos($line, $end)];
}

while (true) {
    $length = null;
    while (($line = fgets($in)) !== false) {
        $line = rtrim($line, "\r\n");
        if ($line === '') {
            break;
        }
        if (stripos($line, 'Content-Length:') === 0) {
            $length = (int) trim(substr($line, 15));
        }
    }
    if ($line === false || $length === null) {
        exit(0);
    }
    $body = '';
    while (strlen($body) < $length) {
        $chunk = fread($in, $length - strlen($body));
        if ($chunk === false || $chunk === '') {
            exit(0);
        }
        $body .= $chunk;
    }
    $message = json_decode($body, true);
    $method = $message['method'] ?? null;
    $id = $message['id'] ?? null;
    $params = $message['params'] ?? [];
    if ($method === 'exit') {
        exit(0);
    }
    if ($method === 'textDocument/didOpen' || $method === 'textDocument/didChange') {
        $uri = $params['textDocument']['uri'];
        send($out, ['jsonrpc' => '2.0', 'method' => 'textDocument/publishDiagnostics', 'params' => [
            'uri' => $uri,
            'version' => $params['textDocument']['version'],
            'diagnostics' => [[
                'range' => range_of(2, 6, 13),
                'severity' => 1,
                'code' => 'P1009',
                'source' => 'fake',
                'message' => "Undefined type 'Missing'.",
            ]],
        ]]);
        continue;
    }
    if ($method === 'workspace/executeCommand' && ($params['command'] ?? '') === 'fake.applyEdit') {
        $commandId = $id;
        send($out, ['jsonrpc' => '2.0', 'id' => 9001, 'method' => 'workspace/applyEdit', 'params' => [
            'label' => 'Insert reviewed marker',
            'edit' => ['changes' => [$uri => [['range' => range_of(1, 0, 0), 'newText' => "// applied by LSP\n"]]]],
        ]]);
        continue;
    }
    if ($method === null && $id === 9001) {
        send($out, ['jsonrpc' => '2.0', 'method' => 'window/logMessage', 'params' => [
            'type' => 3,
            'message' => ($message['result']['applied'] ?? false) ? 'applyEdit acknowledged' : 'applyEdit rejected',
        ]]);
        send($out, ['jsonrpc' => '2.0', 'id' => $commandId, 'result' => null]);
        continue;
    }
    if ($id === null) {
        continue;
    }
    $class = ['name' => 'Greeter', 'kind' => 5, 'uri' => $uri, 'range' => range_of(2, 0, 15), 'selectionRange' => range_of(2, 6, 13), 'detail' => 'App'];
    $result = match ($method) {
        'initialize' => ['capabilities' => [
            'positionEncoding' => 'utf-16',
            'textDocumentSync' => 1,
            'completionProvider' => ['resolveProvider' => false, 'triggerCharacters' => ['$', '>', ':', '\\']],
            'hoverProvider' => true,
            'signatureHelpProvider' => ['triggerCharacters' => ['(', ',']],
            'definitionProvider' => true,
            'typeDefinitionProvider' => true,
            'implementationProvider' => true,
            'referencesProvider' => true,
            'documentSymbolProvider' => true,
            'workspaceSymbolProvider' => true,
            'codeActionProvider' => true,
            'renameProvider' => true,
            'documentFormattingProvider' => true,
            'documentRangeFormattingProvider' => true,
            'foldingRangeProvider' => true,
            'inlayHintProvider' => true,
            'callHierarchyProvider' => true,
            'semanticTokensProvider' => ['legend' => ['tokenTypes' => ['class', 'method'], 'tokenModifiers' => []], 'full' => true],
        ], 'serverInfo' => ['name' => 'fake-php-language-server']],
        'textDocument/completion' => ['isIncomplete' => false, 'items' => [[
            'label' => 'Greeter',
            'kind' => 7,
            'detail' => 'App\\Model\\Greeter',
            'textEdit' => ['range' => range_of(5, 9, 12), 'newText' => 'Greeter'],
            'additionalTextEdits' => [['range' => range_of(1, 0, 0), 'newText' => "use App\\Model\\Greeter;\n"]],
        ]]],
        'textDocument/hover' => ['contents' => ['kind' => 'markdown', 'value' => "```php\n<?php\nclass Greeter { }\n```\nGreets people."]],
        'textDocument/signatureHelp' => ['signatures' => [[
            'label' => 'greet(string $name): string',
            'documentation' => 'Says hello.',
            'parameters' => [['label' => 'string $name']],
        ]], 'activeSignature' => 0, 'activeParameter' => 0],
        'textDocument/definition', 'textDocument/typeDefinition', 'textDocument/implementation' => [['uri' => $uri, 'range' => range_of(2, 6, 13)]],
        'textDocument/references' => [['uri' => $uri, 'range' => range_of(2, 6, 13)], ['uri' => $uri, 'range' => range_of(5, 9, 12)]],
        'textDocument/documentSymbol' => [$class + ['children' => [[
            'name' => 'greet', 'kind' => 6, 'range' => range_of(3, 4, 65), 'selectionRange' => range_of(3, 20, 25),
        ]]]],
        'workspace/symbol' => [['name' => 'Greeter', 'kind' => 5, 'containerName' => 'App', 'location' => ['uri' => $uri, 'range' => range_of(2, 6, 13)]]],
        'textDocument/foldingRange' => [['startLine' => 2, 'endLine' => 4]],
        'textDocument/semanticTokens/full' => ['data' => [2, 6, 7, 0, 0, 1, 20, 5, 1, 0]],
        'textDocument/inlayHint' => [['position' => lsp_pos(3, 39), 'label' => [['value' => ': string']], 'kind' => 1]],
        'textDocument/codeAction' => [[
            'title' => 'Add PHPDoc',
            'kind' => 'refactor',
            'edit' => ['changes' => [$uri => [['range' => range_of(2, 0, 0), 'newText' => "/** Greets. */\n"]]]],
        ], [
            'title' => 'Insert reviewed marker',
            'kind' => 'refactor',
            'command' => ['title' => 'Insert reviewed marker', 'command' => 'fake.applyEdit'],
        ]],
        'textDocument/rename' => ['changes' => [$uri => [['range' => range_of(2, 6, 13), 'newText' => $params['newName'] ?? 'Renamed']]]],
        'textDocument/prepareCallHierarchy' => [$class],
        'callHierarchy/incomingCalls' => [['from' => ['name' => 'greet', 'kind' => 6, 'uri' => $uri, 'range' => range_of(3, 4, 65), 'selectionRange' => range_of(3, 20, 25)], 'fromRanges' => [range_of(3, 20, 25)]]],
        default => null,
    };
    send($out, ['jsonrpc' => '2.0', 'id' => $id, 'result' => $result]);
}

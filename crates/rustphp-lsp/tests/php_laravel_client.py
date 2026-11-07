#!/usr/bin/env python3
"""Scripted LSP client for `rustphp lsp` against a real Laravel project.

    python3 -I php_laravel_client.py /path/to/rustphp /path/to/laravel-copy

The project must be a scratch copy of a Laravel skeleton with `vendor/`
installed (documents are only changed in memory; nothing is written). The
server runs over real stdio with temporary configuration and log
directories. Checks completion, hover, definition (project and vendor),
references, rename, diagnostics and formatting; every wait is bounded.
"""
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import tempfile
import threading
import time

BINARY = str(Path(sys.argv[1]).resolve())
PROJECT = Path(sys.argv[2]).resolve()
TIMEOUT = float(os.environ.get('RUSTPHP_LSP_TIMEOUT', '180'))


class Client:
    def __init__(self, root, scratch):
        self.root = root
        self.messages = queue.Queue()
        self.saved = {}
        self.notifications = []
        self.next_id = 1
        self.stderr = open(scratch / 'stderr.log', 'wb')
        args = ['--config-dir', str(scratch / 'config'), 'lsp', '--log-dir', str(scratch / 'logs')]
        self.process = subprocess.Popen([BINARY, *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        stderr=self.stderr,
                                        env={**os.environ, 'DISPLAY': '', 'WAYLAND_DISPLAY': ''})
        threading.Thread(target=self.read, daemon=True).start()
        capabilities = {
            'workspace': {'workspaceEdit': {'documentChanges': True}, 'configuration': False},
            'textDocument': {
                'completion': {'completionItem': {'snippetSupport': True}},
                'hover': {'contentFormat': ['markdown', 'plaintext']},
                'publishDiagnostics': {'relatedInformation': True},
            },
        }
        result = self.request('initialize', {'processId': os.getpid(), 'rootUri': root.as_uri(),
                                             'capabilities': capabilities,
                                             'initializationOptions': {'diagnosticsDelay': 50}})
        self.capabilities = result['capabilities']
        self.notify('initialized', {})

    def read(self):
        try:
            while True:
                headers = {}
                while True:
                    line = self.process.stdout.readline()
                    if not line:
                        return
                    if line == b'\r\n':
                        break
                    key, value = line.decode().strip().split(':', 1)
                    headers[key.lower()] = value.strip()
                self.messages.put(json.loads(self.process.stdout.read(int(headers['content-length']))))
        except Exception as error:  # surfaced by the next wait
            self.messages.put({'reader_error': str(error)})

    def send(self, message):
        body = json.dumps(message).encode()
        self.process.stdin.write(f'Content-Length: {len(body)}\r\n\r\n'.encode() + body)
        self.process.stdin.flush()

    def notify(self, method, params):
        self.send({'jsonrpc': '2.0', 'method': method, 'params': params})

    def pump(self, deadline):
        message = self.messages.get(timeout=max(0.01, deadline - time.monotonic()))
        assert 'reader_error' not in message, message
        if 'id' in message and 'method' in message:
            # Server → client request (configuration, progress, registration).
            result = [None] * len(message['params'].get('items', [])) if message['method'] == 'workspace/configuration' else None
            self.send({'jsonrpc': '2.0', 'id': message['id'], 'result': result})
        elif 'id' in message:
            self.saved[message['id']] = message
        else:
            self.notifications.append(message)

    def request(self, method, params):
        request_id = self.next_id
        self.next_id += 1
        self.send({'jsonrpc': '2.0', 'id': request_id, 'method': method, 'params': params})
        deadline = time.monotonic() + TIMEOUT
        while request_id not in self.saved:
            self.pump(deadline)
        response = self.saved.pop(request_id)
        assert 'error' not in response, (method, response)
        return response['result']

    def diagnostics(self, uri, accept):
        deadline = time.monotonic() + TIMEOUT
        while True:
            for message in reversed(self.notifications):
                if message.get('method') == 'textDocument/publishDiagnostics' and message['params']['uri'] == uri:
                    if accept(message['params']['diagnostics']):
                        return message['params']['diagnostics']
                    break
            self.pump(deadline)

    def open(self, rel, text=None):
        path = self.root / rel
        uri = path.as_uri()
        self.texts = getattr(self, 'texts', {})
        self.texts[uri] = path.read_text() if text is None else text
        self.notify('textDocument/didOpen', {'textDocument': {'uri': uri, 'languageId': 'php', 'version': 1,
                                                              'text': self.texts[uri]}})
        return uri

    def change(self, uri, text, version):
        self.texts[uri] = text
        self.notify('textDocument/didChange', {'textDocument': {'uri': uri, 'version': version},
                                               'contentChanges': [{'text': text}]})

    def close(self):
        self.request('shutdown', None)
        self.notify('exit', None)
        code = self.process.wait(timeout=30)
        assert code == 0, f'server exited with {code}'


def position(text, needle, delta=0, occurrence=1):
    index = -1
    for _ in range(occurrence):
        index = text.index(needle, index + 1)
    index += delta
    line = text.count('\n', 0, index)
    return {'line': line, 'character': index - (text.rfind('\n', 0, index) + 1)}


def labels(result):
    items = result['items'] if isinstance(result, dict) else result
    return {item['label'] for item in items}


def locations(result):
    if isinstance(result, dict):
        result = [result]
    return [Path(urllib_path(item.get('targetUri', item.get('uri')))) for item in result]


def urllib_path(uri):
    from urllib.parse import unquote, urlparse
    return unquote(urlparse(uri).path)


def apply_edits(text, edits):
    lines = text.split('\n')
    offsets = [0]
    for line in lines:
        offsets.append(offsets[-1] + len(line) + 1)
    def offset(p):
        return offsets[p['line']] + p['character']
    for edit in sorted(edits, key=lambda e: offset(e['range']['start']), reverse=True):
        text = text[:offset(edit['range']['start'])] + edit['newText'] + text[offset(edit['range']['end']):]
    return text


def main():
    assert (PROJECT / 'artisan').is_file() and (PROJECT / 'vendor/autoload.php').is_file(), 'Laravel copy with vendor/ required'
    results = []
    with tempfile.TemporaryDirectory(prefix='lsp-laravel-') as scratch:
        client = Client(PROJECT, Path(scratch))
        caps = client.capabilities
        for capability in ('completionProvider', 'hoverProvider', 'definitionProvider', 'referencesProvider',
                           'renameProvider', 'documentFormattingProvider'):
            assert caps.get(capability), f'missing {capability}: {caps}'
        results.append('capabilities')

        controller = client.open('app/Http/Controllers/UserController.php')
        text = client.texts[controller]
        doc = {'uri': controller}

        # Diagnostics: the unchanged controller is published, then an undefined class shows up.
        client.diagnostics(controller, lambda d: True)
        broken = text.replace('        $user->update($data);', '        $user->update($data);\n        new MissingThing();')
        client.change(controller, broken, 2)
        found = client.diagnostics(controller, lambda d: any('MissingThing' in x['message'] for x in d))
        assert any(x.get('code') == 'PhpUndefinedClassInspection' for x in found), found
        client.change(controller, text, 3)
        client.diagnostics(controller, lambda d: not any('MissingThing' in x['message'] for x in d))
        results.append('diagnostics')

        # Completion after `$user->` (Eloquent model members, inherited from vendor).
        # While the server reports isIncomplete (project index still building)
        # the client asks again, as editors do on the next keystroke.
        deadline = time.monotonic() + TIMEOUT
        while True:
            completion = client.request('textDocument/completion', {'textDocument': doc, 'position': position(text, '$user->update', 7)})
            names = labels(completion)
            if not (isinstance(completion, dict) and completion.get('isIncomplete')) or time.monotonic() > deadline:
                break
            time.sleep(1)
        assert {'update', 'save', 'delete'} <= names, sorted(names)[:80]
        # Static completion on the facade-like model call.
        completion = client.request('textDocument/completion', {'textDocument': doc, 'position': position(text, 'User::query', 6)})
        assert 'query' in labels(completion), sorted(labels(completion))[:80]
        results.append('completion')

        # Hover on Request::validate (vendor docs / signature).
        hover = client.request('textDocument/hover', {'textDocument': doc, 'position': position(text, 'validate(', 2)})
        hover_text = json.dumps(hover)
        assert 'validate' in hover_text, hover
        results.append('hover')

        # Definition: project class and vendor class.
        definition = client.request('textDocument/definition', {'textDocument': doc, 'position': position(text, 'show(User', 6)})
        assert any(str(p).endswith('app/Models/User.php') for p in locations(definition)), definition
        definition = client.request('textDocument/definition', {'textDocument': doc, 'position': position(text, 'Request $request', 2)})
        assert any(str(p).endswith('Illuminate/Http/Request.php') for p in locations(definition)), definition
        results.append('definition')

        # References of App\Models\User from its declaration span files.
        model = client.open('app/Models/User.php')
        model_text = client.texts[model]
        references = client.request('textDocument/references', {'textDocument': {'uri': model}, 'position': position(model_text, 'class User', 7),
                                                                'context': {'includeDeclaration': True}})
        files = {str(p) for p in locations(references)}
        assert any(f.endswith('UserController.php') for f in files) and any(f.endswith('User.php') for f in files), files
        results.append(f'references ({len(references)} in {len(files)} files)')

        # Rename the controller's edit() action: one WorkspaceEdit, not applied.
        rename = client.request('textDocument/rename', {'textDocument': doc, 'position': position(text, 'function edit', 10), 'newName': 'editUser'})
        changes = rename.get('documentChanges') or [{'textDocument': {'uri': u}, 'edits': e} for u, e in rename.get('changes', {}).items()]
        renamed = [c for c in changes if c['textDocument']['uri'] == controller]
        assert renamed and any(e['newText'] == 'editUser' for e in renamed[0]['edits']), rename
        results.append('rename')

        # Formatting public/index.php with the project's PHP code style (PSR-12 defaults).
        index = client.open('public/index.php')
        edits = client.request('textDocument/formatting', {'textDocument': {'uri': index}, 'options': {'tabSize': 4, 'insertSpaces': True}})
        formatted = apply_edits(client.texts[index], edits or [])
        assert "__DIR__ . '/../vendor/autoload.php'" in formatted, formatted
        results.append('formatting')

        client.close()
    print('rustphp lsp on Laravel: ' + ', '.join(results) + ' OK')


if __name__ == '__main__':
    main()

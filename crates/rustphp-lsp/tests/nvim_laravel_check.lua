-- A real editor client for `rustphp lsp`: Neovim's built-in LSP client,
-- headless. Usage (Neovim >= 0.9):
--
--   nvim --headless -u NONE -l nvim_laravel_check.lua /path/to/rustphp /path/to/laravel-copy
--
-- Opens app/Http/Controllers/UserController.php, waits for the client to
-- attach and for diagnostics, then asks for hover, definition, completion,
-- references and formatting through vim.lsp; prints one line per check and
-- exits non-zero on the first failure. Nothing is written to the project.

local binary, project = arg[1], arg[2]
local timeout = 180000

local function fail(message)
  io.stdout:write('FAIL ' .. message .. '\n')
  os.exit(1)
end

local function ok(message)
  io.stdout:write('ok ' .. message .. '\n')
end

local published = false
local default_publish = vim.lsp.handlers['textDocument/publishDiagnostics']
vim.lsp.handlers['textDocument/publishDiagnostics'] = function(err, result, ctx, config)
  published = true
  return default_publish(err, result, ctx, config)
end

local scratch = vim.fn.tempname()
vim.fn.mkdir(scratch, 'p')
local file = project .. '/app/Http/Controllers/UserController.php'
vim.cmd('edit ' .. vim.fn.fnameescape(file))
local buf = vim.api.nvim_get_current_buf()
vim.bo[buf].filetype = 'php'
local client_id = vim.lsp.start({
  name = 'rustphp',
  cmd = { binary, '--config-dir', scratch .. '/config', 'lsp', '--log-dir', scratch .. '/logs' },
  root_dir = project,
  init_options = { diagnosticsDelay = 50 },
}, { bufnr = buf })
if not client_id then
  fail('vim.lsp.start')
end
if not vim.wait(timeout, function()
  local client = vim.lsp.get_client_by_id(client_id)
  return client ~= nil and client.initialized
end, 100) then
  fail('initialize')
end
ok('attached')

local lines = vim.api.nvim_buf_get_lines(buf, 0, -1, false)
local function find(needle, delta)
  for row, line in ipairs(lines) do
    local col = line:find(needle, 1, true)
    if col then
      return { line = row - 1, character = col - 1 + (delta or 0) }
    end
  end
  fail('needle ' .. needle)
end

local function request(method, position, extra)
  local params = vim.tbl_extend('force', {
    textDocument = vim.lsp.util.make_text_document_params(buf),
    position = position,
  }, extra or {})
  local responses = vim.lsp.buf_request_sync(buf, method, params, timeout)
  for _, response in pairs(responses or {}) do
    if response.error then
      fail(method .. ': ' .. vim.inspect(response.error))
    end
    return response.result
  end
  fail(method .. ': no response')
end

-- Diagnostics arrive for the opened buffer (possibly an empty list).
if not vim.wait(timeout, function()
  return published
end, 100) then
  fail('diagnostics')
end
ok('diagnostics (' .. #vim.diagnostic.get(buf) .. ')')

-- Library members need the project index: re-ask while completion is incomplete.
local ready = vim.wait(timeout, function()
  local result = request('textDocument/completion', find('$user->update', 7))
  return result ~= nil and result.isIncomplete == false
end, 1000)
if not ready then
  fail('project index (completion stayed incomplete)')
end
ok('index ready')

local hover = request('textDocument/hover', find('validate(', 2))
if not hover or not vim.inspect(hover):find('validate') then
  fail('hover ' .. vim.inspect(hover))
end
ok('hover')

local definition = request('textDocument/definition', find('show(User', 6))
if not vim.inspect(definition):find('app/Models/User.php', 1, true) then
  fail('definition ' .. vim.inspect(definition))
end
ok('definition')

local completion = request('textDocument/completion', find('$user->update', 7))
local items = completion and (completion.items or completion) or {}
local labels = {}
for _, item in ipairs(items) do
  labels[item.label] = true
end
if not (labels['update'] and labels['save']) then
  fail('completion (' .. #items .. ' items)')
end
ok('completion (' .. #items .. ' items)')

local references = request('textDocument/references', find('show(User', 6), { context = { includeDeclaration = true } })
if not references or #references < 2 then
  fail('references ' .. vim.inspect(references))
end
ok('references (' .. #references .. ')')

local edits = vim.lsp.buf_request_sync(buf, 'textDocument/formatting', {
  textDocument = vim.lsp.util.make_text_document_params(buf),
  options = { tabSize = 4, insertSpaces = true },
}, timeout)
for _, response in pairs(edits or {}) do
  if response.error then
    fail('formatting ' .. vim.inspect(response.error))
  end
end
ok('formatting')

vim.lsp.stop_client(client_id)
vim.wait(5000, function()
  return vim.lsp.get_client_by_id(client_id) == nil
end, 100)
io.stdout:write('rustphp lsp in Neovim ' .. vim.version().major .. '.' .. vim.version().minor .. ': OK\n')
os.exit(0)

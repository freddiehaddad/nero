local t = require('test.testutil')
local n = require('test.functional.testnvim')()

local describe, it, before_each = t.describe, t.it, t.before_each
local eq = t.eq
local retry = t.retry

local clear = n.clear
local api = n.api
local fn = n.fn
local testprg = n.testprg
local exec_lua = n.exec_lua
local eval = n.eval

describe(':terminal', function()
  before_each(function()
    clear()

    exec_lua([[
      local function clipboard(reg, type)
        if type == 'copy' then
          return function(lines)
            vim.g.clipboard_reg = reg
            vim.g.clipboard_lines = lines
            local data = table.concat(lines, '\n')
            vim.g.clipboard_data = data
          end
        end

        if type == 'paste' then
          return function()
            error()
          end
        end

        error('invalid type: ' .. type)
      end

      vim.g.clipboard = {
        name = 'Test',
        copy = {
          ['+'] = clipboard('+', 'copy'),
          ['*'] = clipboard('*', 'copy'),
        },
        paste = {
          ['+'] = clipboard('+', 'paste'),
          ['*'] = clipboard('*', 'paste'),
        },
      }
    ]])
  end)

  local function osc52(arg)
    return string.format('\027]52;;%s\027\\', arg)
  end

  -- Opens a terminal whose clipboard writes are collected in _G.copies. Each nvim_chan_send() to
  -- it is a separate write to the emulator.
  local function open_recording_term()
    exec_lua(function()
      _G.copies = {}
      local function copy(lines)
        table.insert(_G.copies, table.concat(lines, '\n'))
      end
      local function paste()
        return {}
      end
      vim.g.clipboard = {
        name = 'Test',
        copy = { ['+'] = copy, ['*'] = copy },
        paste = { ['+'] = paste, ['*'] = paste },
      }
    end)
    return exec_lua(function()
      return vim.api.nvim_open_term(0, {})
    end)
  end

  it('can write to the system clipboard', function()
    eq('Test', eval('g:clipboard.name'))

    local text = 'Hello, world! This is some\nexample text\nthat spans multiple\nlines'
    local encoded = exec_lua('return vim.base64.encode(...)', text)

    fn.jobstart({ testprg('shell-test'), '-t', osc52(encoded) }, { term = true })

    retry(nil, 1000, function()
      eq(text, exec_lua([[ return vim.g.clipboard_data ]]))
    end)

    -- Multiline payloads must arrive split into separate list items: a newline
    -- inside a single item would be sent to a command-line provider as NUL.
    eq({
      'Hello, world! This is some',
      'example text',
      'that spans multiple',
      'lines',
    }, exec_lua([[ return vim.g.clipboard_lines ]]))
  end)

  it('multiline copy does not send newlines as NUL #41097', function()
    local text = '\nfoo\n\nbar\n'
    local encoded = exec_lua('return vim.base64.encode(...)', text)

    fn.jobstart({ testprg('shell-test'), '-t', osc52(encoded) }, { term = true })

    retry(nil, 1000, function()
      eq({ '', 'foo', '', 'bar', '' }, exec_lua([[ return vim.g.clipboard_lines ]]))
    end)
  end)

  it('writes to the register selected by the OSC 52 selector', function()
    local term = api.nvim_open_term(0, {})
    for _, case in ipairs({ { 'c', '+' }, { 'p', '*' }, { 's', '+' }, { '', '+' } }) do
      local selector, reg = case[1], case[2]
      exec_lua('vim.g.clipboard_reg = nil')
      local text = 'selector ' .. selector
      local encoded = exec_lua('return vim.base64.encode(...)', text)
      api.nvim_chan_send(term, string.format('\027]52;%s;%s\027\\', selector, encoded))
      retry(nil, 1000, function()
        eq({ reg, text }, exec_lua('return { vim.g.clipboard_reg, vim.g.clipboard_data }'))
      end)
    end
  end)

  it('clears the clipboard on an empty OSC 52 payload', function()
    local term = api.nvim_open_term(0, {})
    exec_lua('vim.g.clipboard_lines = nil')
    api.nvim_chan_send(term, '\027]52;c;\027\\')
    retry(nil, 1000, function()
      eq({ '+', { '' } }, exec_lua('return { vim.g.clipboard_reg, vim.g.clipboard_lines }'))
    end)
  end)

  it('emits TermRequest events', function()
    local text = 'Hello from OSC 52'
    local encoded = exec_lua('return vim.base64.encode(...)', text)
    local expected = string.format('\027]52;;%s', encoded)

    exec_lua([[
      vim.g.termrequest_sequence = nil
      vim.api.nvim_create_autocmd('TermRequest', {
        callback = function(ev)
          vim.g.termrequest_sequence = ev.data.sequence
        end,
      })
    ]])

    local term = exec_lua(function()
      _G.input_data = ''
      return vim.api.nvim_open_term(0, {
        on_input = function(_, _, _, data)
          _G.input_data = _G.input_data .. data
        end,
      })
    end)
    api.nvim_chan_send(term, string.format('%s\027\\', expected))

    retry(nil, 1000, function()
      eq(text, exec_lua([[ return vim.g.clipboard_data ]]))
      eq(expected, eval('g:termrequest_sequence'))
    end)

    -- Clipboard query is forwarded to TermRequest, and Nvim answers it with an empty clipboard (for
    -- security).
    api.nvim_chan_send(term, '\027]52;c;?\027\\')
    retry(nil, 1000, function()
      eq('\027]52;c;?', eval('g:termrequest_sequence'))
      eq('\027]52;c;\027\\', exec_lua('return _G.input_data'))
    end)
  end)

  -- Each query gets a reply that names the selections that it names, in its order and each once,
  -- as xterm does, or "s0" when it names none, as a write does then (#631). Upstream answers "c"
  -- for a single other name, and nothing for several. Data other than "?" gets no reply.
  it('answers a query with an empty clipboard that names its selections #807', function()
    local term = exec_lua(function()
      _G.input_data = ''
      return vim.api.nvim_open_term(0, {
        on_input = function(_, _, _, data)
          _G.input_data = _G.input_data .. data
        end,
      })
    end)
    local function reply(...)
      exec_lua('_G.input_data = ""')
      for _, part in ipairs({ ... }) do
        api.nvim_chan_send(term, part)
      end
      -- DSR's reply shows that the emulator has handled everything before it.
      api.nvim_chan_send(term, '\027[5n')
      local got
      retry(nil, 1000, function()
        got = exec_lua('return _G.input_data')
        eq('\027[0n', got:sub(-4))
      end)
      return got:sub(1, -5)
    end
    eq('\027]52;c;\007', reply('\027]52;c;?\007'))
    eq('\027]52;p;\027\\', reply('\027]52;p;?\027\\'))
    eq('\027]52;q;\007', reply('\027]52;q;?\007'))
    eq('\027]52;pc;\007', reply('\027]52;pc;?\007'))
    eq('\027]52;cp;\007', reply('\027]52;cpc;?\007'))
    eq('\027]52;s0;\007', reply('\027]52;;?\007'))
    eq('\027]52;s0;\007', reply('\027]52;x;?\007'))
    eq('\027]52;cp;\027\\', reply('\027]52;c', 'p;', '?', '\027\\'))
    eq('', reply('\027]52;c;?x\007'))
    eq('', reply('\027]52;c;??\007'))
    eq('', reply('\027]52;c;?', 'aA==\007'))
    eq('', reply('\027]52;?\007'))
    -- None of them wrote to the clipboard.
    eq(0, fn.exists('g:clipboard_data'))
  end)

  it('does not write for a query or a request without data, even split #628', function()
    local term = open_recording_term()
    local cases = {
      { '\027]52;c;?', '\027\\' },
      { '\027]52;c;?', '\007' },
      { '\027]52;c', '\007' },
      { '\027]52;c\027\\' },
      { '\027]52\007' },
      { '\027]52;\007' },
    }
    local expected = {}
    for i, parts in ipairs(cases) do
      for _, part in ipairs(parts) do
        api.nvim_chan_send(term, part)
      end
      -- A write after the case shows that the case's own write, if any, was handled.
      local marker = 'case ' .. i
      local encoded = exec_lua('return vim.base64.encode(...)', marker)
      api.nvim_chan_send(term, '\027]52;c;' .. encoded .. '\027\\')
      table.insert(expected, marker)
      retry(nil, 1000, function()
        eq(marker, exec_lua('return _G.copies[#_G.copies]'))
      end)
    end
    eq(expected, exec_lua('return _G.copies'))
  end)

  it('keeps the end of base64 data without padding #630', function()
    local term = open_recording_term()
    local cases = {
      { '\027]52;c;aGVsbG8\027\\' },
      { '\027]52;c;aGVsbA\007' },
      { '\027]52;c;aA\007' },
      { '\027]52;c;aGVsbG', '8\007' },
      { '\027]52;c;aGVsbG8', '\027\\' },
      { '\027]52;c;' .. ('aGVsbG8g'):rep(600) .. 'aGVsbG8\007' },
    }
    for _, parts in ipairs(cases) do
      for _, part in ipairs(parts) do
        api.nvim_chan_send(term, part)
      end
    end
    retry(nil, 1000, function()
      eq(#cases, exec_lua('return #_G.copies'))
    end)
    eq(
      { 'hello', 'hell', 'h', 'hello', 'hello', ('hello '):rep(600) .. 'hello' },
      exec_lua('return _G.copies')
    )
  end)

  it('leaves the clipboard unchanged for data that is not valid base64 #629', function()
    local term = open_recording_term()
    local cases = {
      { '\027]52;c;aGVs!bG8=\007' },
      { '\027]52;c;aGVs bG8=\007' },
      { '\027]52;c;aA==;\007' },
      { '\027]52;c;!\007' },
      { '\027]52;c;aGVsb\007' },
      { '\027]52;c;a\007' },
      { '\027]52;c;=\007' },
      { '\027]52;c;aA=\007' },
      { '\027]52;c;aGVsbG8==\007' },
      { '\027]52;c;aA==b\007' },
      { '\027]52;c;aGk=aGk=\007' },
      { '\027]52;c;aGVs', '!bG8=\007' },
      { '\027]52;c;' .. ('aGVsbG8g'):rep(600), 'b\027\\' },
    }
    local expected = {}
    for i, parts in ipairs(cases) do
      for _, part in ipairs(parts) do
        api.nvim_chan_send(term, part)
      end
      -- A write after the case shows that the case's own write, if any, was handled.
      local marker = 'case ' .. i
      local encoded = exec_lua('return vim.base64.encode(...)', marker)
      api.nvim_chan_send(term, '\027]52;c;' .. encoded .. '\027\\')
      table.insert(expected, marker)
      retry(nil, 1000, function()
        eq(marker, exec_lua('return _G.copies[#_G.copies]'))
      end)
    end
    eq(expected, exec_lua('return _G.copies'))
  end)

  it('treats DEL in the data as a byte outside the base64 alphabet #620', function()
    local term = open_recording_term()
    api.nvim_chan_send(term, '\027]52;c;aGVs\127bG8=\007')
    api.nvim_chan_send(term, '\027]52;c;aA==\007')
    retry(nil, 1000, function()
      eq({ 'h' }, exec_lua('return _G.copies'))
    end)
  end)

  -- xterm sets every selection a write names; upstream ignores a write that names more than one.
  it('sets the register of each selection that a write names #631', function()
    exec_lua(function()
      _G.copies = {}
      local function copy(reg)
        return function(lines)
          table.insert(_G.copies, reg .. table.concat(lines, '\n'))
        end
      end
      local function paste()
        return {}
      end
      vim.g.clipboard = {
        name = 'Test',
        copy = { ['+'] = copy('+'), ['*'] = copy('*') },
        paste = { ['+'] = paste, ['*'] = paste },
      }
    end)
    local term = exec_lua(function()
      return vim.api.nvim_open_term(0, {})
    end)
    -- h, i, j, k, l, m and n.
    for _, write in ipairs({
      'cp;aA==',
      'c;aQ==',
      'p;ag==',
      'pc;aw==',
      'ps;bA==',
      's0;bQ==',
      ';bg==',
    }) do
      api.nvim_chan_send(term, '\027]52;' .. write .. '\007')
    end
    local expected = { '+h', '*h', '+i', '*j', '+k', '*k', '+l', '*l', '+m', '+n' }
    retry(nil, 1000, function()
      eq(#expected, exec_lua('return #_G.copies'))
    end)
    eq(expected, exec_lua('return _G.copies'))
  end)
end)

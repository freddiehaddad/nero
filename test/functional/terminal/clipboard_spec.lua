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

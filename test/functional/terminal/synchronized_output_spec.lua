local t = require('test.testutil')
local n = require('test.functional.testnvim')()
local Screen = require('test.functional.ui.screen')

local describe, it, before_each = t.describe, t.it, t.before_each
local clear = n.clear
local api = n.api
local command = n.command
local exec_lua = n.exec_lua
local eq = t.eq
local retry = t.retry
local poke_eventloop = n.poke_eventloop
local assert_alive = n.assert_alive

local CSI = '\027['

describe(':terminal synchronized output (mode 2026)', function()
  local screen, chan, buf

  before_each(function()
    clear()
    screen = Screen.new(50, 7)
    buf = api.nvim_create_buf(true, true)
    chan = api.nvim_open_term(buf, {})
    api.nvim_win_set_buf(0, buf)
  end)

  it('renders content sent inside a synchronized update', function()
    api.nvim_chan_send(chan, CSI .. '?2026h')
    api.nvim_chan_send(chan, 'synced line 1\r\n')
    api.nvim_chan_send(chan, 'synced line 2\r\n')
    api.nvim_chan_send(chan, CSI .. '?2026l')
    screen:expect([[
      ^synced line 1                                     |
      synced line 2                                     |
                                                        |*4
                                                        |
    ]])
  end)

  it('renders all lines from a synchronized update', function()
    api.nvim_chan_send(chan, CSI .. '?2026h')
    for i = 1, 5 do
      api.nvim_chan_send(chan, 'line ' .. i .. '\r\n')
    end
    api.nvim_chan_send(chan, CSI .. '?2026l')
    screen:expect([[
      ^line 1                                            |
      line 2                                            |
      line 3                                            |
      line 4                                            |
      line 5                                            |
                                                        |
                                                        |
    ]])
    -- Buffer lines should also match.
    local lines = api.nvim_buf_get_lines(buf, 0, -1, true)
    eq('line 1', lines[1])
    eq('line 2', lines[2])
    eq('line 5', lines[5])
  end)

  it('handles multiple synchronized update cycles', function()
    -- First cycle.
    api.nvim_chan_send(chan, CSI .. '?2026h')
    api.nvim_chan_send(chan, 'cycle 1\r\n')
    api.nvim_chan_send(chan, CSI .. '?2026l')
    screen:expect([[
      ^cycle 1                                           |
                                                        |*5
                                                        |
    ]])

    -- Second cycle.
    api.nvim_chan_send(chan, CSI .. '?2026h')
    api.nvim_chan_send(chan, 'cycle 2\r\n')
    api.nvim_chan_send(chan, CSI .. '?2026l')
    screen:expect([[
      ^cycle 1                                           |
      cycle 2                                           |
                                                        |*4
                                                        |
    ]])
  end)

  it('works with content before and after sync', function()
    -- Unsynchronized content.
    api.nvim_chan_send(chan, 'before\r\n')
    poke_eventloop()
    screen:expect([[
      ^before                                            |
                                                        |*5
                                                        |
    ]])

    -- Synchronized content.
    api.nvim_chan_send(chan, CSI .. '?2026h')
    api.nvim_chan_send(chan, 'during\r\n')
    api.nvim_chan_send(chan, CSI .. '?2026l')
    screen:expect([[
      ^before                                            |
      during                                            |
                                                        |*4
                                                        |
    ]])

    -- More unsynchronized content.
    api.nvim_chan_send(chan, 'after\r\n')
    screen:expect([[
      ^before                                            |
      during                                            |
      after                                             |
                                                        |*3
                                                        |
    ]])
  end)

  it('does not crash when mode 2026 is set and queried', function()
    api.nvim_chan_send(chan, CSI .. '?2026h')
    assert_alive()
    api.nvim_chan_send(chan, CSI .. '?2026l')
    assert_alive()
  end)

  it('defers screen update during sync mode', function()
    -- Establish a known screen state first.
    api.nvim_chan_send(chan, 'visible\r\n')
    screen:expect([[
      ^visible                                           |
                                                        |*5
                                                        |
    ]])
    -- Begin sync and send more content — screen should not change.
    api.nvim_chan_send(chan, CSI .. '?2026h')
    api.nvim_chan_send(chan, 'deferred\r\n')
    screen:expect_unchanged()
    -- End sync — now the deferred content should appear.
    api.nvim_chan_send(chan, CSI .. '?2026l')
    screen:expect([[
      ^visible                                           |
      deferred                                          |
                                                        |*4
                                                        |
    ]])
  end)

  it('handles rapid sync on/off toggling', function()
    for i = 1, 5 do
      api.nvim_chan_send(chan, CSI .. '?2026h')
      api.nvim_chan_send(chan, 'rapid ' .. i .. '\r\n')
      api.nvim_chan_send(chan, CSI .. '?2026l')
    end
    screen:expect([[
      ^rapid 1                                           |
      rapid 2                                           |
      rapid 3                                           |
      rapid 4                                           |
      rapid 5                                           |
                                                        |
                                                        |
    ]])
  end)

  -- Resizing the window ends a synchronized update, as libghostty-vt's resize does: the program
  -- draws its picture again at the new size, and the pty gets the new size only when the terminal
  -- shows the screen (#850).
  it('ends a synchronized update when the window is resized #850', function()
    for _, case in ipairs({
      { 'resize 5', 2, { 'one', 'twoZ', '', '', '' } },
      { 'resize 1 | resize 5', 2, { 'one', 'twoZ', '', '', '' } },
      { 'vnew', 2, { 'one', 'twoZ', '', '', '', '' } },
      { 'echo', 1, { '', '', '', '', '', '' } },
    }) do
      clear()
      command('set laststatus=0')
      command('resize 6')
      local term = exec_lua(function()
        _G.input = {}
        local term_chan = vim.api.nvim_open_term(0, {
          on_input = function(_, _, _, data)
            table.insert(_G.input, data)
          end,
        })
        return {
          chan = term_chan,
          buf = vim.api.nvim_get_current_buf(),
          win = vim.api.nvim_get_current_win(),
        }
      end)
      api.nvim_chan_send(term.chan, 'one\r\n' .. CSI .. '?2026htwo')
      poke_eventloop()
      command(case[1])
      local rows, cols = api.nvim_win_get_height(term.win), api.nvim_win_get_width(term.win)
      -- Wait until the terminal has the window's size: the cursor stops at its bottom-right corner.
      retry(nil, nil, function()
        exec_lua('_G.input = {}')
        api.nvim_chan_send(term.chan, '\0277' .. CSI .. '99;999H' .. CSI .. '6n\0278')
        poke_eventloop()
        eq(('%s%d;%dR'):format(CSI, rows, cols), table.concat(exec_lua('return _G.input')))
      end)
      exec_lua('_G.input = {}')
      api.nvim_chan_send(term.chan, CSI .. '?2026$pZ')
      retry(nil, nil, function()
        eq(('%s?2026;%d$y'):format(CSI, case[2]), table.concat(exec_lua('return _G.input')))
        local got = api.nvim_buf_get_lines(term.buf, 0, -1, false)
        for i, line in ipairs(got) do
          got[i] = line:gsub('%s+$', '')
        end
        eq(case[3], got, case[1])
      end)
    end
  end)

  -- A window change that ends at the terminal's size doesn't resize it, so the update goes on and
  -- the buffer keeps the last frame. Neovim keeps the size pending, which refreshes the terminal
  -- and shows the unfinished frame (#852).
  it('keeps a synchronized update when the window ends at its size #852', function()
    for _, cmd in ipairs({ 'resize 1 | resize 6', 'resize 5 | resize 6', 'split | close' }) do
      clear()
      command('set laststatus=0')
      command('resize 6')
      local term = exec_lua(function()
        _G.input = {}
        local other_buf = vim.api.nvim_create_buf(false, true)
        return {
          other = vim.api.nvim_open_term(other_buf, {}),
          other_buf = other_buf,
          chan = vim.api.nvim_open_term(0, {
            on_input = function(_, _, _, data)
              table.insert(_G.input, data)
            end,
          }),
          buf = vim.api.nvim_get_current_buf(),
        }
      end)
      local function lines()
        local got = api.nvim_buf_get_lines(term.buf, 0, -1, false)
        for i, line in ipairs(got) do
          got[i] = line:gsub('%s+$', '')
        end
        return got
      end
      api.nvim_chan_send(term.chan, 'one\r\n')
      retry(nil, nil, function()
        eq({ 'one', '', '', '', '', '' }, lines())
      end)
      api.nvim_chan_send(term.chan, CSI .. '?2026htwo')
      poke_eventloop()
      command(cmd)
      eq(6, api.nvim_win_get_height(0), cmd)
      -- One timer refreshes every terminal, so once another terminal's output shows, a refresh of
      -- this one would have happened too.
      api.nvim_chan_send(term.other, 'mark')
      retry(nil, nil, function()
        eq('mark', (api.nvim_buf_get_lines(term.other_buf, 0, 1, false)[1]:gsub('%s+$', '')))
      end)
      exec_lua('_G.input = {}')
      api.nvim_chan_send(term.chan, CSI .. '?2026$p')
      retry(nil, nil, function()
        eq(CSI .. '?2026;1$y', table.concat(exec_lua('return _G.input')), cmd)
      end)
      eq({ 'one', '', '', '', '', '' }, lines(), cmd)
    end
  end)
end)

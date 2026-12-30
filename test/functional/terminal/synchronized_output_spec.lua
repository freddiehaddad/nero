local t = require('test.testutil')
local n = require('test.functional.testnvim')()
local Screen = require('test.functional.ui.screen')

local describe, it, before_each, finally = t.describe, t.it, t.before_each, t.finally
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

  -- A program that stops in the middle of a frame, because it crashed or lost its connection,
  -- would leave the terminal showing its last frame, and hold the requests and input that wait for
  -- the end of the update, until a resize. An update ends by itself a second after the program last
  -- started it, as in Ghostty and foot. Neovim has no limit (#1034).
  describe('time limit #1034', function()
    -- Tests run with NVIM_TEST, where an update has no limit unless the test gives one, so this
    -- runs Nvim without it.
    it('ends an update a second after it starts', function()
      local script = t.tmpname()
      finally(function()
        os.remove(script)
      end)
      t.write_file(
        script,
        [[
          local input = {}
          local chan = vim.api.nvim_open_term(0, {
            on_input = function(_, _, _, data)
              table.insert(input, data)
            end,
          })
          local start = vim.uv.hrtime()
          vim.api.nvim_chan_send(chan, '\027[?2026hframe')
          local ended = vim.wait(10000, function()
            return vim.api.nvim_buf_get_lines(0, 0, 1, false)[1] == 'frame'
          end, 1)
          local ms = (vim.uv.hrtime() - start) / 1e6
          vim.api.nvim_chan_send(chan, '\027[?2026$p')
          io.stdout:write(vim.json.encode({ ended = ended, ms = ms, reply = table.concat(input) }))
        ]]
      )
      local env = exec_lua(function()
        local env = vim.fn.environ()
        env.NVIM_TEST = nil
        return env
      end)
      local res = n.system_sync(
        { n.nvim_prog, '--clean', '--headless', '-l', script },
        { env = env, clear_env = true }
      )
      local out = vim.json.decode(res.stdout)
      eq({ true, CSI .. '?2026;2$y' }, { out.ended, out.reply }, res.stderr)
      t.ok(out.ms >= 999, '>= 999 ms', out.ms)
    end)

    it('counts from the last start of each update', function()
      clear({ env = { __NVIM_TEST_TERM_SYNC_LIMIT = '300' } })
      local res = exec_lua(function()
        local function open()
          local term = { input = {} }
          term.buf = vim.api.nvim_create_buf(false, true)
          term.chan = vim.api.nvim_open_term(term.buf, {
            on_input = function(_, _, _, data)
              table.insert(term.input, data)
            end,
          })
          return term
        end
        local terms = { a = open(), b = open() }
        vim.api.nvim_chan_send(terms.a.chan, '\027[?2026hframe')
        -- Timers fire only when the loop runs, so A starts its update again, and B starts one,
        -- before the timer can end A's first, however long this takes.
        local start = vim.uv.hrtime()
        while vim.uv.hrtime() - start < 100e6 do
        end
        local restart = vim.uv.hrtime()
        vim.api.nvim_chan_send(terms.a.chan, '\027[?2026h')
        vim.api.nvim_chan_send(terms.b.chan, '\027[?2026hframe')
        local ms = {}
        vim.wait(10000, function()
          for name, term in pairs(terms) do
            if not ms[name] and vim.api.nvim_buf_get_lines(term.buf, 0, 1, false)[1] == 'frame' then
              ms[name] = (vim.uv.hrtime() - restart) / 1e6
            end
          end
          return ms.a and ms.b
        end, 1)
        local replies = {}
        for name, term in pairs(terms) do
          vim.api.nvim_chan_send(term.chan, '\027[?2026$p')
          replies[name] = table.concat(term.input)
        end
        return { ms = ms, replies = replies }
      end)
      eq({ a = CSI .. '?2026;2$y', b = CSI .. '?2026;2$y' }, res.replies)
      t.ok(res.ms.a >= 299 and res.ms.b >= 299, '>= 299 ms', vim.inspect(res.ms))
    end)

    it('counts from the start, not from later output', function()
      clear({ env = { __NVIM_TEST_TERM_SYNC_LIMIT = '300' } })
      local res = exec_lua(function()
        local buf = vim.api.nvim_get_current_buf()
        local chan = vim.api.nvim_open_term(buf, {})
        local start = vim.uv.hrtime()
        vim.api.nvim_chan_send(chan, '\027[?2026hframe')
        -- The program writes more of its frame while the timer could fire, until the update ends
        -- or long after it should have.
        local ended = false
        while not ended and vim.uv.hrtime() - start < 3000e6 do
          vim.wait(20)
          ended = vim.api.nvim_buf_get_lines(buf, 0, 1, false)[1] == 'frame'
          vim.api.nvim_chan_send(chan, '\027[m')
        end
        return { ended = ended, ms = (vim.uv.hrtime() - start) / 1e6 }
      end)
      eq(true, res.ended, vim.inspect(res))
      t.ok(res.ms >= 299, '>= 299 ms', res.ms)
    end)

    -- Rows go into history during the update, so the request waits for its end, and so does what
    -- the terminal sends to the program after it: the reply to CSI 6 n and the keys typed (#965).
    it('lets the requests and input that wait for the end go on', function()
      clear({ env = { __NVIM_TEST_TERM_SYNC_LIMIT = '200' } })
      command('autocmd! nvim.terminal TermRequest')
      local term = exec_lua(function()
        _G.input, _G.seen = {}, {}
        vim.api.nvim_create_autocmd('TermRequest', {
          callback = function(ev)
            local row = ev.data.cursor[1]
            local line = vim.api.nvim_buf_get_lines(ev.buf, row - 1, row, true)[1]
            table.insert(_G.seen, { ev.data.cursor, line })
          end,
        })
        return vim.api.nvim_open_term(0, {
          on_input = function(_, _, _, data)
            table.insert(_G.input, data)
          end,
        })
      end)
      api.nvim_chan_send(
        term,
        CSI .. '?2026h' .. ('line\r\n'):rep(30) .. '\027]133;A\007$ ' .. CSI .. '6n'
      )
      n.feed('iabc')
      retry(nil, nil, function()
        eq({ { { 31, 0 }, '$ ' } }, exec_lua('return _G.seen'))
        t.matches('^\027%[%d+;3Rabc$', table.concat(exec_lua('return _G.input')))
      end)
    end)
  end)
end)

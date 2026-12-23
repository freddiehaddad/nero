local t = require('test.testutil')
local n = require('test.functional.testnvim')()

local tt = require('test.functional.testterm')
local describe, it, before_each = t.describe, t.it, t.before_each
local clear, eq, api = n.clear, t.eq, n.api
local exec_lua = n.exec_lua
local poke_eventloop = n.poke_eventloop
local retry = t.retry
local feed = n.feed
local command = n.command
local feed_data = tt.feed_data
local enter_altscreen = tt.enter_altscreen
local exit_altscreen = tt.exit_altscreen

describe(':terminal altscreen', function()
  local screen

  before_each(function()
    clear()
    screen = tt.setup_screen()
    feed_data({
      'line1',
      'line2',
      'line3',
      'line4',
      'line5',
      'line6',
      'line7',
      'line8',
      '',
    })
    screen:expect([[
      line4                                             |
      line5                                             |
      line6                                             |
      line7                                             |
      line8                                             |
      ^                                                  |
      {5:-- TERMINAL --}                                    |
    ]])
    enter_altscreen()
    screen:expect([[
                                                        |*5
      ^                                                  |
      {5:-- TERMINAL --}                                    |
    ]])
    eq(10, api.nvim_buf_line_count(0))
  end)

  it('preserves contents with winbar when switching from buffer with signcolumn', function()
    command('setglobal signcolumn=yes')
    command('setlocal winbar=terminal')
    screen:expect({ any = 'rows: 5, cols: 50' })
    -- rightmost chars YZ would be lost without #42681
    feed_data(('X'):rep(48) .. 'YZ')
    screen:expect([[
      {5:terminal                                          }|
                                                        |*3
      rows: 5, cols: 50                                 |
      XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXY^Z|
      {5:-- TERMINAL --}                                    |
    ]])
    command('enew | buffer #')
    screen:expect_unchanged()
  end)

  it('wont clear lines already in the scrollback', function()
    feed('<c-\\><c-n>gg')
    screen:expect([[
      ^tty ready                                         |
      line1                                             |
      line2                                             |
      line3                                             |
                                                        |*3
    ]])
    -- ED 3 is no-op in altscreen
    feed_data('\027[3J')
    screen:expect_unchanged()
  end)

  describe('restores buffer state', function()
    local function test_exit_altscreen_restores_buffer_state()
      exit_altscreen()
      screen:expect([[
        line4                                             |
        line5                                             |
        line6                                             |
        line7                                             |
        line8                                             |
        ^                                                  |
        {5:-- TERMINAL --}                                    |
      ]])
      feed('<c-\\><c-n>gg')
      screen:expect([[
        ^tty ready                                         |
        line1                                             |
        line2                                             |
        line3                                             |
        line4                                             |
        line5                                             |
                                                          |
      ]])
    end

    it('after exit', function()
      test_exit_altscreen_restores_buffer_state()
    end)

    it('after ED 2 and ED 3 and exit', function()
      feed_data('\027[H\027[2J\027[3J')
      screen:expect([[
        ^                                                  |
                                                          |*5
        {5:-- TERMINAL --}                                    |
      ]])
      test_exit_altscreen_restores_buffer_state()
    end)
  end)

  describe('with lines printed after the screen height limit', function()
    before_each(function()
      feed_data({
        'line9',
        'line10',
        'line11',
        'line12',
        'line13',
        'line14',
        'line15',
        'line16',
        '',
      })
      screen:expect([[
        line12                                            |
        line13                                            |
        line14                                            |
        line15                                            |
        line16                                            |
        ^                                                  |
        {5:-- TERMINAL --}                                    |
      ]])
    end)

    it('wont modify line count', function()
      eq(10, api.nvim_buf_line_count(0))
    end)

    it('wont modify lines in the scrollback', function()
      feed('<c-\\><c-n>gg')
      screen:expect([[
        ^tty ready                                         |
        line1                                             |
        line2                                             |
        line3                                             |
        line12                                            |
        line13                                            |
                                                          |
      ]])
    end)
  end)

  describe('after height is decreased by 2', function()
    local function wait_removal()
      screen:try_resize(screen._width, screen._height - 2)
      screen:expect([[
                                                          |*2
        rows: 4, cols: 50                                 |
        ^                                                  |
        {5:-- TERMINAL --}                                    |
      ]])
    end

    it('removes 2 lines from the bottom of the visible buffer', function()
      wait_removal()
      feed('<c-\\><c-n>4k')
      -- The resize pushed line4 and line5, the primary screen's first rows, into history, and kept
      -- the blank row its cursor is on (#653). libvterm pushed blank rows of the alternate screen
      -- instead (#636). Upstream adds the primary screen's rows to history when the program leaves
      -- the alternate screen, so it shows line3 here, and has 8 lines; adding them at once is an
      -- intentional difference (MAINTAIN.md).
      screen:expect([[
        ^line5                                             |
                                                          |*2
        rows: 4, cols: 50                                 |
                                                          |
      ]])
      eq(10, api.nvim_buf_line_count(0))
    end)

    describe('and after exit', function()
      before_each(function()
        wait_removal()
        exit_altscreen()
      end)

      it('restore buffer state', function()
        -- The resize kept the row the primary screen's cursor was on (#653).
        screen:expect([[
          line6                                             |
          line7                                             |
          line8                                             |
          ^                                                  |
          {5:-- TERMINAL --}                                    |
        ]])
      end)
    end)
  end)
end)

describe(':terminal altscreen resize', function()
  --- Opens a terminal in the current window, whose `on_input` appends to `_G.input_data`. Returns
  --- its channel.
  local function open_term()
    return exec_lua(function()
      _G.input_data = ''
      return vim.api.nvim_open_term(0, {
        on_input = function(_, _, _, data)
          _G.input_data = _G.input_data .. data
        end,
      })
    end)
  end

  --- Runs `cmd` and waits until the terminal of `chan` has the window's size: the windows resize a
  --- terminal when its buffer is refreshed (#758). Setting mode 2048 reports the size at once.
  local function resize(chan, cmd)
    command(cmd)
    local size = ('\027[48;%d;%d;0;0t'):format(
      api.nvim_win_get_height(0),
      api.nvim_win_get_width(0)
    )
    retry(nil, nil, function()
      exec_lua('_G.input_data = ""')
      api.nvim_chan_send(chan, '\027[?2048h\027[?2048l')
      poke_eventloop()
      eq(size, exec_lua('return _G.input_data'))
    end)
  end

  -- A resize while the alternate screen is active pushes the primary screen's rows that no longer
  -- fit into history. libvterm, and so Neovim 0.13, pushed the alternate screen's rows instead, and
  -- the primary screen's were lost (#636).
  it('pushes the primary screen into history #636', function()
    clear()
    local chan = open_term()
    local primary, alternate = {}, {}
    for i = 1, 30 do
      primary[i] = 'P' .. i
    end
    for i = 1, 20 do
      alternate[i] = 'A' .. i
    end
    api.nvim_chan_send(chan, table.concat(primary, '\r\n'))
    api.nvim_chan_send(chan, '\027[?1049h\027[H' .. table.concat(alternate, '\r\n'))
    poke_eventloop()
    eq(true, api.nvim_win_get_height(0) > 20)
    resize(chan, 'resize 8')
    api.nvim_chan_send(chan, '\027[?1049l')
    retry(nil, nil, function()
      local lines = api.nvim_buf_get_lines(0, 0, -1, false)
      for i, line in ipairs(lines) do
        lines[i] = line:gsub('%s+$', '')
      end
      eq(primary, lines)
    end)
  end)

  -- The resize keeps the row that the primary screen's cursor was on, so what the program prints
  -- after leaving the alternate screen goes below line8 instead of over it (#653).
  it("keeps the row of the primary screen's cursor #653", function()
    local lines = { 'tty ready' }
    for i = 1, 8 do
      lines[#lines + 1] = 'line' .. i
    end
    for _, case in ipairs({
      { '\027[?1049h\027[H', '\027[?1049lX', { 'X' } },
      -- Mode 47 doesn't save the cursor: the cursor was on the blank row when the screens switched.
      { '\027[?47h\027[2J\027[4;1Halt', '\027[?47l\r\nX', { '', 'X' } },
    }) do
      clear()
      command('resize 6')
      local chan = open_term()
      api.nvim_chan_send(chan, table.concat(lines, '\r\n') .. '\r\n' .. case[1])
      poke_eventloop()
      resize(chan, 'resize 4')
      api.nvim_chan_send(chan, case[2])
      local expected = vim.list_extend(vim.deepcopy(lines), case[3])
      retry(nil, nil, function()
        local got = api.nvim_buf_get_lines(0, 0, -1, false)
        for i, line in ipairs(got) do
          got[i] = line:gsub('%s+$', '')
        end
        eq(expected, got, case[1])
      end)
    end
  end)
end)

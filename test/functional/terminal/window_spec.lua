local t = require('test.testutil')
local n = require('test.functional.testnvim')()
local Screen = require('test.functional.ui.screen')

local tt = require('test.functional.testterm')
local describe, it, before_each = t.describe, t.it, t.before_each
local feed_data = tt.feed_data
local feed_csi = tt.feed_csi
local refresh_term = tt.refresh_term
local feed, clear = n.feed, n.clear
local poke_eventloop = n.poke_eventloop
local exec_lua = n.exec_lua
local command = n.command
local retry = t.retry
local eq = t.eq
local eval = n.eval
local skip = t.skip
local is_os = t.is_os
local testprg = n.testprg
local api = n.api
local fn = n.fn

describe(':terminal window', function()
  before_each(clear)

  -- A terminal window sets 'wrap' and 'smoothscroll', where Neovim sets 'nowrap' (#943).
  it('sets local values of window options #29325', function()
    command('setglobal nowrap nosmoothscroll list')
    command('terminal')
    eq({ 1, 1, 0 }, eval('[&l:wrap, &wrap, &g:wrap]'))
    eq({ 1, 1, 0 }, eval('[&l:smoothscroll, &smoothscroll, &g:smoothscroll]'))
    eq({ 0, 0, 1 }, eval('[&l:list, &list, &g:list]'))
    command('enew')
    eq({ 0, 0, 0 }, eval('[&l:wrap, &wrap, &g:wrap]'))
    eq({ 0, 0, 0 }, eval('[&l:smoothscroll, &smoothscroll, &g:smoothscroll]'))
    eq({ 1, 1, 1 }, eval('[&l:list, &list, &g:list]'))
    command('buffer #')
    eq({ 1, 1, 0 }, eval('[&l:wrap, &wrap, &g:wrap]'))
    eq({ 1, 1, 0 }, eval('[&l:smoothscroll, &smoothscroll, &g:smoothscroll]'))
    eq({ 0, 0, 1 }, eval('[&l:list, &list, &g:list]'))
    command('new')
    eq({ 0, 0, 0 }, eval('[&l:wrap, &wrap, &g:wrap]'))
    eq({ 0, 0, 0 }, eval('[&l:smoothscroll, &smoothscroll, &g:smoothscroll]'))
    eq({ 1, 1, 1 }, eval('[&l:list, &list, &g:list]'))
  end)

  it('keeps the cursor put on resize when the line above it is full width', function()
    local screen = Screen.new(50, 7)
    local buf = api.nvim_create_buf(true, true)
    local chan = api.nvim_open_term(buf, {})
    api.nvim_win_set_buf(0, buf)
    feed('i')
    api.nvim_chan_send(chan, 'l1\r\nl2\r\nl3\r\nl4\r\n' .. ('A'):rep(50) .. '\r\nX')
    screen:expect([[
      l1                                                |
      l2                                                |
      l3                                                |
      l4                                                |
      AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA|
      X^                                                 |
      {5:-- TERMINAL --}                                    |
    ]])
    screen:try_resize(50, 6)
    screen:expect([[
      l2                                                |
      l3                                                |
      l4                                                |
      AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA|
      X^                                                 |
      {5:-- TERMINAL --}                                    |
    ]])
  end)

  it('resets horizontal scroll on resize #35331', function()
    skip(is_os('win'), 'Too flaky on Windows')
    local screen = tt.setup_screen(0, { testprg('shell-test'), 'INTERACT' })
    -- Neovim's terminal windows set 'nowrap', which this horizontal scroll needs; Nero's set
    -- 'wrap' (#943).
    command('setlocal nowrap')
    command('set statusline=%{win_getid()} splitright')
    screen:expect([[
      interact $ ^                                       |
                                                        |*5
      {5:-- TERMINAL --}                                    |
    ]])
    feed_data(('A'):rep(30))
    screen:expect([[
      interact $ AAAAAAAAAAAAAAAAAAAAAAAAAAAAAA^         |
                                                        |*5
      {5:-- TERMINAL --}                                    |
    ]])
    -- Neovim's buffer gets the two rows of the narrower terminal. Nero keeps the line that the
    -- program printed whole (#971), so the window scrolls sideways to its cursor, as it does for
    -- any line longer than a 'nowrap' window, and the buffer has a line fewer than the screen.
    command('vnew | wincmd p')
    screen:expect([[
      AAAAAAAAAAAA^            │                         |
                              │{100:~                        }|*3
      {100:~                       }│{100:~                        }|
      {120:1000                     }{2:1001                     }|
      {5:-- TERMINAL --}                                    |
    ]])

    feed([[<C-\><C-N><C-W>o]])
    screen:expect([[
      interact $ AAAAAAAAAAAAAAAAAAAAAAAAAAAAA^A         |
                                                        |*6
    ]])
    -- Window with less room scrolls anyway to keep its cursor in-view. The line that the program
    -- printed stays whole (#971), so the rest of it is off to the right in both windows.
    feed('gg25|20<C-W>v')
    screen:expect([[
      interact $ AAAAAAAAAAAAAAAAAA│act $ AAAAAAAAAAAAA^A|
                                   │                    |*3
      {100:~                            }│{100:~                   }|
      {119:1000                          }{120:1002                }|
                                                        |
    ]])
  end)

  it('keeps the view on the same lines when its width changes', function()
    Screen.new(40, 8)
    local buf = api.nvim_create_buf(true, true)
    local chan = api.nvim_open_term(buf, {})
    api.nvim_win_set_buf(0, buf)
    local term_win = api.nvim_get_current_win()
    local lines = {}
    for i = 0, 29 do
      table.insert(lines, ('L%02d'):format(i) .. ('.'):rep((i * 7) % 35))
    end
    api.nvim_chan_send(chan, table.concat(lines, '\r\n'))
    -- Waits for the terminal's refresh at the window's width. Neovim waits for the last line,
    -- which is too long for half the window, to be wrapped or not. Nero keeps each line that the
    -- program printed whole (#971), so the line stays.
    local function wait_refresh()
      refresh_term(chan)
      eq(lines[30], api.nvim_buf_get_lines(buf, -2, -1, true)[1])
    end
    wait_refresh()

    -- Returns the line IDs at the top of the terminal window and under its cursor.
    local function view_ids()
      local topline = eval(('getwininfo(%d)[0].topline'):format(term_win))
      local cursor = api.nvim_win_get_cursor(term_win)[1]
      local function id(lnum)
        return api.nvim_buf_get_lines(buf, lnum - 1, lnum, true)[1]:sub(1, 3)
      end
      return { id(topline), id(cursor) }
    end

    local top = fn.search('^L10', 'n')
    fn.winrestview({ topline = top, lnum = top + 2 })
    eq({ 'L10', 'L12' }, view_ids())
    command('vnew')
    wait_refresh()
    eq({ 'L10', 'L12' }, view_ids())
    command('close')
    wait_refresh()
    eq({ 'L10', 'L12' }, view_ids())
  end)
end)

-- A window narrower than its terminal wraps the terminal's rows. With 'smoothscroll' its top line
-- can show only its end, so that the window is full. Terminal mode doesn't draw the `<<<` marker
-- over that line, so the window shows the program's screen as it is (#943).
describe(':terminal window narrower than its terminal #943', function()
  local screen --- @type test.functional.ui.screen
  local chan --- @type integer

  local function row(i)
    return ('row%d:abcdefghijklmnopqrstuvwx'):format(i)
  end

  --- The top line of the current window, the columns of it scrolled off, and the cursor.
  local function view()
    local v = fn.winsaveview()
    return { v.topline, v.skipcol, v.lnum, v.col }
  end

  --- `view()` of window `nr`, without making it the current window for the editor.
  local function view_of(nr)
    return exec_lua(function(win)
      return vim.api.nvim_win_call(win, function()
        local v = vim.fn.winsaveview()
        return { v.topline, v.skipcol, v.lnum, v.col }
      end)
    end, fn.win_getid(nr))
  end

  --- `view_of(nr)` without the cursor, as buffer-update callbacks of the terminal see it at each
  --- write: `{firstline, lastline, new_lastline, topline, skipcol}`, in `_G.views`.
  local function record_views(nr)
    exec_lua(function(win)
      _G.views = {}
      vim.api.nvim_buf_attach(vim.api.nvim_win_get_buf(win), false, {
        on_lines = function(_, _, _, first, last, new_last)
          local v = vim.api.nvim_win_call(win, vim.fn.winsaveview)
          table.insert(_G.views, { first, last, new_last, v.topline, v.skipcol })
        end,
      })
    end, fn.win_getid(nr))
  end

  -- A terminal as wide as the 29-column window on the right, with 5 lines of 29 characters and a
  -- prompt. The 20-column window on the left shows each line in two rows. Without 'redrawdebug',
  -- the screen shows only what the editor redraws. The ruler shows the cursor line and the line
  -- count, so that the screen changes at each refresh.
  before_each(function()
    clear()
    command('set laststatus=0 redrawdebug= ruler rulerformat=%l/%L')
    screen = Screen.new(50, 7)
    screen:add_extra_attr_ids({
      [100] = {
        bold = true,
        foreground = Screen.colors.White,
        background = Screen.colors.DarkGreen,
      },
      [101] = { foreground = Screen.colors.White, background = Screen.colors.DarkGreen },
    })
    chan = api.nvim_open_term(0, {})
    command('vsplit | vertical resize 20')
    local lines = {}
    for i = 1, 5 do
      lines[i] = row(i)
    end
    api.nvim_chan_send(chan, table.concat(lines, '\r\n') .. '\r\n$ ')
    screen:expect([[
      ^row1:abcdefghijklmno│row1:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row2:abcdefghijklmnopqrstuvwx|
      row2:abcdefghijklmno│row3:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row4:abcdefghijklmnopqrstuvwx|
      row3:abcdefghijklmno│row5:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │$                            |
                                      1/6               |
    ]])
  end)

  it('shows the end of the screen in Terminal mode and keeps that view in Normal mode', function()
    -- The window starts in the middle of line 3, so that the prompt is on its last row.
    local terminal_view = [[
      pqrstuvwx           │row1:abcdefghijklmnopqrstuvwx|
      row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      $ ^                  │$                            |
      {5:-- TERMINAL --}                  6/6               |
    ]]
    feed('i')
    screen:expect(terminal_view)
    eq({ 3, 20, 6, 2 }, view())
    -- Normal mode draws the marker, as in any buffer. The cursor moves back a cell, as Neovim's
    -- does, and the view stays.
    feed([[<C-\><C-N>]])
    screen:expect([[
      {1:<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      $^                   │$                            |
                                      6/6               |
    ]])
    eq({ 3, 20, 6, 1 }, view())
    feed('i')
    screen:expect(terminal_view)
    eq({ 3, 20, 6, 2 }, view())
    -- The program's cursor on the cells under the marker.
    api.nvim_chan_send(chan, '\027[3;22H')
    screen:expect([[
      p^qrstuvwx           │row1:abcdefghijklmnopqrstuvwx|
      row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      $                   │$                            |
      {5:-- TERMINAL --}                  3/6               |
    ]])
    eq({ 3, 20, 3, 21 }, view())
    -- Leaving Terminal mode keeps the view and puts the cursor under the marker, as a jump there
    -- does in any buffer (#952).
    feed([[<C-\><C-N>]])
    screen:expect([[
      {1:^<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      $                   │$                            |
                                      3/6               |
    ]])
    eq({ 3, 20, 3, 20 }, view())
  end)

  it('draws the marker in the other windows of the terminal', function()
    command('split')
    fn.winrestview({ topline = 3, skipcol = 20, lnum = 4, col = 0 })
    screen:expect([[
      {1:<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      ^row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      {100:[Scratch] [-]    4/6}│row4:abcdefghijklmnopqrstuvwx|
      row1:abcdefghijklmno│row5:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │$                            |
                                      1/6               |
    ]])
    command('wincmd j')
    feed('i')
    screen:expect([[
      {1:<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      {101:[Scratch] [-]    4/6}│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      $ ^                  │$                            |
      {5:-- TERMINAL --}                  6/6               |
    ]])
    eq({ 5, 20, 6, 2 }, view())
    -- Output that changes the top line of the window above draws its marker again.
    api.nvim_chan_send(chan, '\0277\027[3;1HROW3\0278')
    screen:expect([[
      {1:<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │ROW3:abcdefghijklmnopqrstuvwx|
      {101:[Scratch] [-]    4/6}│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      $ ^                  │$                            |
      {5:-- TERMINAL --}                  6/6               |
    ]])
    feed([[<C-\><C-N>]])
    screen:expect([[
      {1:<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │ROW3:abcdefghijklmnopqrstuvwx|
      {101:[Scratch] [-]    4/6}│row4:abcdefghijklmnopqrstuvwx|
      {1:<<<}stuvwx           │row5:abcdefghijklmnopqrstuvwx|
      $^                   │$                            |
                                      6/6               |
    ]])
  end)

  it('keeps the end of the last line at the bottom of a window that follows the output', function()
    feed('G')
    screen:expect([[
      {1:<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      ^$                   │$                            |
                                      6/6               |
    ]])
    api.nvim_chan_send(chan, '\r\n' .. row(6))
    screen:expect([[
      {1:<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      $                   │row4:abcdefghijklmnopqrstuvwx|
      ^row6:abcdefghijklmno│row5:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │$                            |
                                      7/7               |
    ]])
    eq({ 4, 20, 7, 0 }, view())
  end)

  it('keeps the view of a window that does not follow the output', function()
    command('setlocal scrollback=1')
    fn.winrestview({ topline = 3, skipcol = 20, lnum = 4, col = 0 })
    screen:expect([[
      {1:<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      ^row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      $                   │$                            |
                                      4/6               |
    ]])
    -- The output moves row1 into history.
    api.nvim_chan_send(chan, '\r\n' .. row(6))
    screen:expect([[
      {1:<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      ^row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      $                   │$                            |
                                      4/7               |
    ]])
    eq({ 3, 20, 4, 0 }, view())
    -- History drops row1, above the top line.
    api.nvim_chan_send(chan, '\r\n' .. row(7))
    screen:expect([[
      {1:<<<}stuvwx           │row2:abcdefghijklmnopqrstuvwx|
      ^row4:abcdefghijklmno│row3:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row4:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row5:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │$                            |
      $                   │row6:abcdefghijklmnopqrstuvwx|
                                      3/7               |
    ]])
    eq({ 2, 20, 3, 0 }, view())
    -- A resize keeps the cell at the start of the top row in that row.
    command('vertical resize 15')
    screen:expect([[
      {1:<<<}nopqrstuvwx │row2:abcdefghijklmnopqrstuvwx     |
      ^row4:abcdefghij│row3:abcdefghijklmnopqrstuvwx     |
      klmnopqrstuvwx │row4:abcdefghijklmnopqrstuvwx     |
      row5:abcdefghij│row5:abcdefghijklmnopqrstuvwx     |
      klmnopqrstuvwx │$                                 |
      $              │row6:abcdefghijklmnopqrstuvwx     |
                                      3/7               |
    ]])
    eq({ 2, 15, 3, 0 }, view())
  end)

  it('keeps the start of the top row on the top row through a resize', function()
    fn.winrestview({ topline = 3, skipcol = 20, lnum = 4, col = 0 })
    command('vertical resize 15')
    screen:expect([[
      {1:<<<}nopqrstuvwx │row1:abcdefghijklmnopqrstuvwx     |
      ^row4:abcdefghij│row2:abcdefghijklmnopqrstuvwx     |
      klmnopqrstuvwx │row3:abcdefghijklmnopqrstuvwx     |
      row5:abcdefghij│row4:abcdefghijklmnopqrstuvwx     |
      klmnopqrstuvwx │row5:abcdefghijklmnopqrstuvwx     |
      $              │$                                 |
                                      4/6               |
    ]])
    eq({ 3, 15, 4, 0 }, view())
    -- At 20 columns that cell is on the first row of the line.
    command('vertical resize 20')
    screen:expect([[
      row3:abcdefghijklmno│row1:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row2:abcdefghijklmnopqrstuvwx|
      ^row4:abcdefghijklmno│row3:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row4:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row5:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │$                            |
                                      4/6               |
    ]])
    eq({ 3, 0, 4, 0 }, view())
  end)

  it('keeps the view when the program rewrites a row above it', function()
    fn.winrestview({ topline = 3, skipcol = 20, lnum = 4, col = 0 })
    api.nvim_chan_send(chan, '\0277\027[1;1HROW1\0278')
    screen:expect([[
      {1:<<<}stuvwx           │ROW1:abcdefghijklmnopqrstuvwx|
      ^row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      $                   │$                            |
                                      4/6               |
    ]])
    eq({ 3, 20, 4, 0 }, view())
  end)

  it('shows the whole top line when the program erases it', function()
    fn.winrestview({ topline = 3, skipcol = 20, lnum = 4, col = 0 })
    api.nvim_chan_send(chan, '\0277\027[3;1H\027[2K\0278')
    screen:expect([[
                          │row1:abcdefghijklmnopqrstuvwx|
      ^row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │                             |
      row5:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      $                   │$                            |
                                      4/6               |
    ]])
    eq({ 3, 0, 4, 0 }, view())
  end)

  it('keeps spaces written at the end of a line, which can take another row', function()
    -- The terminal keeps the spaces a program writes at the end of a line, as Neovim does since
    -- neovim/neovim#16423: completion plugins read "$ ls " as "$ ls" without them, and the cursor
    -- could not reach the space in Normal mode. A program can write them up to the last column, as
    -- ConPTY on Windows can after a resize. A window narrower than the terminal then shows them in
    -- another row, as it shows the rows that full-screen programs fill to the last column. That is
    -- intended: with 'wrap', a window shows each line whole (#943). Erased cells are not kept.
    local spaces = (' '):rep(27)
    api.nvim_chan_send(chan, '\0277\027[1;1H\027[2Kab' .. spaces .. '\027[2;1H\027[2Kcd\0278')
    screen:expect([[
      ^ab                  │ab                           |
                          │cd                           |
      cd                  │row3:abcdefghijklmnopqrstuvwx|
      row3:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      row4:abcdefghijkl{1:@@@}│$                            |
                                      1/6               |
    ]])
    eq({ 'ab' .. spaces, 'cd' }, api.nvim_buf_get_lines(0, 0, 2, true))
  end)

  it("keeps the view when a lower 'scrollback' drops lines above it", function()
    api.nvim_chan_send(chan, '\r\n' .. row(6) .. '\r\n' .. row(7) .. '\r\n' .. row(8))
    retry(nil, nil, function()
      eq(row(8), api.nvim_buf_get_lines(0, -2, -1, true)[1])
    end)
    fn.winrestview({ topline = 5, skipcol = 20, lnum = 6, col = 0 })
    screen:expect([[
      {1:<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      ^$                   │row2:abcdefghijklmnopqrstuvwx|
      row6:abcdefghijklmno│row3:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row4:abcdefghijklmnopqrstuvwx|
      row7:abcdefghijklmno│row5:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │$                            |
                                      6/9               |
    ]])
    command('setlocal scrollback=1')
    screen:expect([[
      {1:<<<}stuvwx           │row3:abcdefghijklmnopqrstuvwx|
      ^$                   │row4:abcdefghijklmnopqrstuvwx|
      row6:abcdefghijklmno│row5:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │$                            |
      row7:abcdefghijklmno│row6:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row7:abcdefghijklmnopqrstuvwx|
                                      4/7               |
    ]])
    eq({ 3, 20, 4, 0 }, view())
  end)

  -- The window moves down with the lines, so when history drops its top line, it starts at the next
  -- line, which it shows from its start.
  it('shows the whole next line when history drops the top line', function()
    api.nvim_chan_send(chan, '\r\n' .. row(6) .. '\r\n' .. row(7))
    retry(nil, nil, function()
      eq(8, api.nvim_buf_line_count(0))
    end)
    fn.winrestview({ topline = 1, skipcol = 20, lnum = 3, col = 0 })
    screen:expect([[
      {1:<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      row2:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      ^row3:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      row4:abcdefghijkl{1:@@@}│$                            |
                                      3/8               |
    ]])
    -- Lowering 'scrollback' drops row1.
    command('setlocal scrollback=1')
    screen:expect([[
      row2:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      ^row3:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      row4:abcdefghijklmno│$                            |
      pqrstuvwx           │row6:abcdefghijklmnopqrstuvwx|
                                      2/7               |
    ]])
    eq({ 1, 0, 2, 0 }, view())
    -- Output drops row2.
    fn.winrestview({ topline = 1, skipcol = 20, lnum = 2, col = 0 })
    screen:expect([[
      {1:<<<}stuvwx           │row2:abcdefghijklmnopqrstuvwx|
      ^row3:abcdefghijklmno│row3:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row4:abcdefghijklmnopqrstuvwx|
      row4:abcdefghijklmno│row5:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │$                            |
      row5:abcdefghijkl{1:@@@}│row6:abcdefghijklmnopqrstuvwx|
                                      2/7               |
    ]])
    api.nvim_chan_send(chan, '\r\n' .. row(8))
    screen:expect([[
      ^row3:abcdefghijklmno│row3:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row4:abcdefghijklmnopqrstuvwx|
      row4:abcdefghijklmno│row5:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │$                            |
      row5:abcdefghijklmno│row6:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row7:abcdefghijklmnopqrstuvwx|
                                      1/7               |
    ]])
    eq({ 1, 0, 1, 0 }, view())
  end)

  -- A full reset clears history and moves the window to line 1, which then has the program's new
  -- output. The window isn't the current one, which the editor would scroll to show its cursor.
  it('shows the whole first line after a full reset', function()
    api.nvim_chan_send(chan, '\r\n' .. row(6) .. '\r\n' .. row(7))
    retry(nil, nil, function()
      eq(8, api.nvim_buf_line_count(0))
    end)
    fn.winrestview({ topline = 3, skipcol = 20, lnum = 4, col = 0 })
    command('wincmd l')
    screen:expect([[
      {1:<<<}stuvwx           │^row1:abcdefghijklmnopqrstuvwx|
      row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      $                   │$                            |
                                      1/8               |
    ]])
    api.nvim_chan_send(chan, '\027c' .. row(9))
    screen:expect([[
      row9:abcdefghijklmno│^row9:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │                             |
                          │                             |*4
                                      1/6               |
    ]])
    eq({ 1, 0, 1, 0 }, view_of(1))
  end)

  -- The callbacks draw the window with the whole top line, which the terminal then scrolls off
  -- again.
  it('keeps the view when buffer-update callbacks redraw it', function()
    command('setlocal scrollback=1')
    fn.winrestview({ topline = 3, skipcol = 20, lnum = 4, col = 0 })
    exec_lua(function()
      vim.api.nvim_buf_attach(0, false, {
        on_lines = function()
          vim.cmd.redraw()
        end,
      })
    end)
    screen:expect([[
      {1:<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      ^row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      $                   │$                            |
                                      4/6               |
    ]])
    api.nvim_chan_send(chan, '\r\n' .. row(6))
    screen:expect([[
      {1:<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      ^row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      $                   │$                            |
                                      4/7               |
    ]])
    eq({ 3, 20, 4, 0 }, view())
    api.nvim_chan_send(chan, '\r\n' .. row(7))
    screen:expect([[
      {1:<<<}stuvwx           │row2:abcdefghijklmnopqrstuvwx|
      ^row4:abcdefghijklmno│row3:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row4:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row5:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │$                            |
      $                   │row6:abcdefghijklmnopqrstuvwx|
                                      3/7               |
    ]])
    eq({ 2, 20, 3, 0 }, view())
    -- The program rewrites the top line, which keeps its length.
    api.nvim_chan_send(chan, '\0277\027[1;1HROW1\0278')
    screen:expect([[
      {1:<<<}stuvwx           │row2:abcdefghijklmnopqrstuvwx|
      ^row4:abcdefghijklmno│ROW1:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row4:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row5:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │$                            |
      $                   │row6:abcdefghijklmnopqrstuvwx|
                                      3/7               |
    ]])
    eq({ 2, 20, 3, 0 }, view())
  end)

  -- Each write of the terminal reports its lines to the callbacks, and the later writes of the same
  -- refresh keep the view that a callback sets.
  it('keeps a view that buffer-update callbacks change', function()
    command('vertical resize 10 | setlocal scrollback=1')
    fn.winrestview({ topline = 3, skipcol = 10, lnum = 4, col = 0 })
    exec_lua(function(win)
      vim.api.nvim_buf_attach(0, false, {
        on_lines = function()
          local v = _G.scroll
          if v then
            _G.scroll = nil
            vim.api.nvim_win_call(win, function()
              vim.fn.winrestview(v)
            end)
          end
        end,
      })
    end, api.nvim_get_current_win())
    screen:expect([[
      {1:<<<}ijklmno│row1:abcdefghijklmnopqrstuvwx          |
      pqrstuvwx │row2:abcdefghijklmnopqrstuvwx          |
      ^row4:abcde│row3:abcdefghijklmnopqrstuvwx          |
      fghijklmno│row4:abcdefghijklmnopqrstuvwx          |
      pqrstuvwx │row5:abcdefghijklmnopqrstuvwx          |
      row5:ab{1:@@@}│$                                      |
                                      4/6               |
    ]])
    exec_lua(function()
      _G.scroll = { topline = 3, skipcol = 20 }
    end)
    api.nvim_chan_send(chan, '\r\n' .. row(6))
    screen:expect([[
      {1:<<<}stuvwx │row1:abcdefghijklmnopqrstuvwx          |
      ^row4:abcde│row2:abcdefghijklmnopqrstuvwx          |
      fghijklmno│row3:abcdefghijklmnopqrstuvwx          |
      pqrstuvwx │row4:abcdefghijklmnopqrstuvwx          |
      row5:abcde│row5:abcdefghijklmnopqrstuvwx          |
      fghijkl{1:@@@}│$                                      |
                                      4/7               |
    ]])
    eq({ 3, 20, 4, 0 }, view())
    -- The first callback runs after the terminal drops row1, which moves the view up a line.
    exec_lua(function()
      _G.scroll = { topline = 2, skipcol = 10 }
    end)
    api.nvim_chan_send(chan, '\r\n' .. row(7))
    screen:expect([[
      {1:<<<}ijklmno│row2:abcdefghijklmnopqrstuvwx          |
      pqrstuvwx │row3:abcdefghijklmnopqrstuvwx          |
      ^row4:abcde│row4:abcdefghijklmnopqrstuvwx          |
      fghijklmno│row5:abcdefghijklmnopqrstuvwx          |
      pqrstuvwx │$                                      |
      row5:ab{1:@@@}│row6:abcdefghijklmnopqrstuvwx          |
                                      3/7               |
    ]])
    eq({ 2, 10, 3, 0 }, view())
  end)

  -- While the terminal writes its lines, a window that follows the output keeps its view on the
  -- same text, also when history drops a line: its top line moves with its text, as in any other
  -- window (#953). After the writes the window follows the output again. The lines that the
  -- program printed don't change as they go into history, so the terminal writes its new lines
  -- once (#971).
  it('shows buffer-update callbacks the view of a window that follows the output', function()
    command('setlocal scrollback=1')
    feed('G')
    screen:expect([[
      {1:<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      ^$                   │$                            |
                                      6/6               |
    ]])
    exec_lua(function()
      _G.views = {}
      vim.api.nvim_buf_attach(0, false, {
        on_lines = function()
          local v = vim.fn.winsaveview()
          table.insert(_G.views, { v.topline, v.skipcol })
        end,
      })
    end)
    api.nvim_chan_send(chan, '\r\n' .. row(6))
    screen:expect([[
      {1:<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      $                   │row4:abcdefghijklmnopqrstuvwx|
      ^row6:abcdefghijklmno│row5:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │$                            |
                                      7/7               |
    ]])
    eq({ 4, 20, 7, 0 }, view())
    eq({ { 3, 20 } }, exec_lua('return _G.views'))
    exec_lua('_G.views = {}')
    api.nvim_chan_send(chan, '\r\n' .. row(7))
    screen:expect([[
      {1:<<<}stuvwx           │row2:abcdefghijklmnopqrstuvwx|
      $                   │row3:abcdefghijklmnopqrstuvwx|
      row6:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      ^row7:abcdefghijklmno│$                            |
      pqrstuvwx           │row6:abcdefghijklmnopqrstuvwx|
                                      7/7               |
    ]])
    eq({ 4, 20, 7, 0 }, view())
    eq({ { 3, 20 }, { 3, 20 } }, exec_lua('return _G.views'))
    eq('', eval('v:errmsg'))
  end)

  -- While history drops lines, buffer-update callbacks find every position in the terminal's
  -- buffer on one of its lines. The cursor of a window that follows the output, the `'"` mark and
  -- the position that a window remembers on the last line move with their text, and go to the end
  -- of the output after the write. Neovim leaves them on the old last line, past the end of the
  -- buffer, where `:redraw` fails with E315 and reading their lines fails (#953).
  describe('keeps positions in the buffer for buffer-update callbacks #953', function()
    --- Makes the current window follow the output, with the `'"` mark and the position that a
    --- window in another tab page remembers on the last line. At each write, `_G.seen` gets the
    --- line count and the lines of the current window's cursor, the mark and the position, and
    --- `_G.errs` gets what fails for code that reads these lines or redraws.
    local function watch_positions()
      command('set showtabline=0')
      command('tab split | normal! G')
      local other = fn.win_getid()
      command('enew | tabprevious | normal! G')
      api.nvim_buf_set_mark(0, '"', api.nvim_buf_line_count(0), 0, {})
      exec_lua(function(tabwin)
        local buf = vim.api.nvim_get_current_buf()
        local win = vim.api.nvim_get_current_win()
        _G.seen, _G.errs = {}, {}
        _G.positions = function()
          return {
            vim.api.nvim_buf_line_count(buf),
            vim.api.nvim_win_get_cursor(win)[1],
            vim.api.nvim_buf_get_mark(buf, '"')[1],
            vim.api.nvim_win_call(tabwin, function()
              return vim.fn.getbufinfo(buf)[1].lnum
            end),
          }
        end
        vim.api.nvim_buf_attach(buf, false, {
          on_lines = function()
            local seen = _G.positions()
            table.insert(_G.seen, seen)
            for k = 2, 4 do
              local ok, err = pcall(vim.api.nvim_buf_get_lines, buf, seen[k] - 1, seen[k], true)
              if not ok then
                table.insert(_G.errs, err)
              end
            end
            local ok, err = pcall(vim.cmd.redraw)
            if not ok then
              table.insert(_G.errs, err)
            end
          end,
        })
      end, other)
    end

    -- History keeps `row4`. The window on the left follows the output.
    local dropped = [[
      {1:<<<}stuvwx           │row4:abcdefghijklmnopqrstuvwx|
      row7:abcdefghijklmno│row5:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │$                            |
      row8:abcdefghijklmno│row6:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row7:abcdefghijklmnopqrstuvwx|
      ^$                   │row8:abcdefghijklmnopqrstuvwx|
                                      7/7               |
    ]]

    it('when output drops lines', function()
      command('setlocal scrollback=1')
      watch_positions()
      api.nvim_chan_send(chan, ('\r\n%s\r\n%s\r\n%s\r\n$ '):format(row(6), row(7), row(8)))
      screen:expect(dropped)
      eq({}, exec_lua('return _G.errs'))
      -- Three lines dropped, each reported (#1040), and the write. The positions are on the last
      -- line, the prompt, whose text moved from line 6 to line 3, and then at the end.
      eq(
        { { 5, 3, 3, 3 }, { 4, 3, 3, 3 }, { 3, 3, 3, 3 }, { 7, 3, 3, 3 } },
        exec_lua('return _G.seen')
      )
      eq({ 7, 7, 7, 7 }, exec_lua('return _G.positions()'))
    end)

    it("when lowering 'scrollback' drops lines", function()
      api.nvim_chan_send(chan, ('\r\n%s\r\n%s\r\n%s\r\n$ '):format(row(6), row(7), row(8)))
      retry(nil, nil, function()
        eq(10, api.nvim_buf_line_count(0))
      end)
      watch_positions()
      command('setlocal scrollback=1')
      screen:expect(dropped)
      eq({}, exec_lua('return _G.errs'))
      -- History drops `row1` to `row3`, each reported (#1040). The positions are on the prompt.
      eq({ { 9, 7, 7, 7 }, { 8, 7, 7, 7 }, { 7, 7, 7, 7 } }, exec_lua('return _G.seen'))
      eq({ 7, 7, 7, 7 }, exec_lua('return _G.positions()'))
    end)
  end)

  -- Only the current window has its view checked before the screen is drawn.
  it('keeps the end of the output at the bottom of another following window', function()
    feed('G')
    command('wincmd l')
    api.nvim_chan_send(chan, '\r\n' .. row(6))
    screen:expect([[
      {1:<<<}stuvwx           │^row1:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      $                   │row4:abcdefghijklmnopqrstuvwx|
      row6:abcdefghijklmno│row5:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │$                            |
                                      1/7               |
    ]])
    eq({ 4, 20, 7, 0 }, view_of(1))
    -- The last lines fill the window.
    api.nvim_chan_send(chan, '\r\n$ ')
    screen:expect([[
      row5:abcdefghijklmno│^row1:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row2:abcdefghijklmnopqrstuvwx|
      $                   │row3:abcdefghijklmnopqrstuvwx|
      row6:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      $                   │$                            |
                                      1/8               |
    ]])
    eq({ 5, 0, 8, 0 }, view_of(1))
  end)

  -- The editor scrolls a window without 'smoothscroll' only to keep the cursor in view, inside a
  -- line taller than the window.
  it("keeps the cursor in view in a following window without 'smoothscroll'", function()
    api.nvim_chan_send(chan, '\r\n' .. row(6))
    retry(nil, nil, function()
      eq(7, api.nvim_buf_line_count(0))
    end)
    command('split | resize 1 | setlocal nosmoothscroll | normal! G$')
    screen:expect([[
      {1:<<<}stuvw^x           │row1:abcdefghijklmnopqrstuvwx|
      {100:[Scratch] [-]    7/7}│row2:abcdefghijklmnopqrstuvwx|
      row1:abcdefghijklmno│row3:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row4:abcdefghijklmnopqrstuvwx|
      row2:abcdefghijklmno│row5:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │$                            |
                                      1/7               |
    ]])
    eq({ 7, 20, 7, 28 }, view())
    command('wincmd j')
    -- The program rewrites its last line.
    api.nvim_chan_send(chan, '\rROW6')
    screen:expect([[
      {1:<<<}stuvwx           │row1:abcdefghijklmnopqrstuvwx|
      {101:[Scratch] [-]    7/7}│row2:abcdefghijklmnopqrstuvwx|
      ^row1:abcdefghijklmno│row3:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row4:abcdefghijklmnopqrstuvwx|
      row2:abcdefghijklmno│row5:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │$                            |
                                      1/7               |
    ]])
    eq({ 7, 20, 7, 28 }, view_of(1))
  end)

  -- A window that keeps its width while the terminal narrows keeps its view, as a window of a
  -- normal buffer does: the lines that the program printed don't change (#971).
  it('keeps the view of a window that keeps its width when the terminal narrows', function()
    command('set noequalalways winwidth=1 | vsplit | wincmd l | enew | wincmd h')
    api.nvim_win_set_width(0, 10)
    command('setlocal winfixwidth')
    fn.winrestview({ topline = 5, skipcol = 20, lnum = 5, col = 25 })
    command('wincmd l')
    screen:expect([[
      {1:<<<}stuvwx │^         │row1:abcdefghijklmnopqrstuvwx|
      $         │{1:~        }│row2:abcdefghijklmnopqrstuvwx|
      {1:~         }│{1:~        }│row3:abcdefghijklmnopqrstuvwx|
      {1:~         }│{1:~        }│row4:abcdefghijklmnopqrstuvwx|
      {1:~         }│{1:~        }│row5:abcdefghijklmnopqrstuvwx|
      {1:~         }│{1:~        }│$                            |
                                      0/1               |
    ]])
    -- The window of the terminal on the right gives columns to the empty window.
    api.nvim_win_set_width(fn.win_getid(3), 15)
    screen:expect([[
      {1:<<<}stuvwx │^                       │row1:abcdefghij|
      $         │{1:~                      }│klmnopqrstuvwx |
      {1:~         }│{1:~                      }│row2:abcdefghij|
      {1:~         }│{1:~                      }│klmnopqrstuvwx |
      {1:~         }│{1:~                      }│row3:abcdefghij|
      {1:~         }│{1:~                      }│klmnopqrstuvwx |
                                      0/1               |
    ]])
    refresh_term(chan)
    eq({ 5, 20, 5, 25 }, view_of(1))
    eq(6, api.nvim_buf_line_count(fn.winbufnr(1)))
  end)

  -- A resize changes none of the lines that the program printed, also when a taller screen takes
  -- the end of the newest line of history back onto the screen (#971). Buffer-update callbacks see
  -- no change, and a window below that line keeps its view, as a window of a normal buffer does.
  it('keeps the view of a window below a line of history that a resize cuts', function()
    command('set noequalalways winwidth=1 | vsplit | wincmd l | enew | wincmd h')
    api.nvim_win_set_width(0, 10)
    command('setlocal winfixwidth')
    -- row1 goes into history; the screen then has short lines, with the cursor on the last.
    api.nvim_chan_send(
      chan,
      '\r\n' .. row(6) .. '\027[H\027[2Ja\r\n' .. ('n'):rep(20) .. '\r\nb\r\nc\r\nd\r\ne'
    )
    local lines = { row(1), 'a', ('n'):rep(20), 'b', 'c', 'd', 'e' }
    retry(nil, nil, function()
      eq(lines, api.nvim_buf_get_lines(0, 0, -1, true))
    end)
    -- At 20 columns row1 takes two rows of the screen.
    record_views(1)
    api.nvim_win_set_width(fn.win_getid(3), 20)
    screen:expect([[
      ^row1:abcde│                  │row1:abcdefghijklmno|
      fghijklmno│{1:~                 }│pqrstuvwx           |
      pqrstuvwx │{1:~                 }│a                   |
      a         │{1:~                 }│nnnnnnnnnnnnnnnnnnnn|
      nnnnnnnnnn│{1:~                 }│b                   |
      nnnnnnnnnn│{1:~                 }│c                   |
                                      1/7               |
    ]])
    refresh_term(chan)
    eq({}, exec_lua('return _G.views'))
    fn.winrestview({ topline = 3, skipcol = 10, lnum = 3, col = 15 })
    command('wincmd l')
    screen:expect([[
      {1:<<<}nnnnnnn│^                  │row1:abcdefghijklmno|
      b         │{1:~                 }│pqrstuvwx           |
      c         │{1:~                 }│a                   |
      d         │{1:~                 }│nnnnnnnnnnnnnnnnnnnn|
      e         │{1:~                 }│b                   |
      {1:~         }│{1:~                 }│c                   |
                                      0/1               |
    ]])
    -- A row more takes the end of row1 back onto the screen.
    screen:try_resize(50, 8)
    screen:expect([[
      {1:<<<}nnnnnnn│^                  │row1:abcdefghijklmno|
      b         │{1:~                 }│pqrstuvwx           |
      c         │{1:~                 }│a                   |
      d         │{1:~                 }│nnnnnnnnnnnnnnnnnnnn|
      e         │{1:~                 }│b                   |
      {1:~         }│{1:~                 }│c                   |
      {1:~         }│{1:~                 }│d                   |
                                      0/1               |
    ]])
    refresh_term(chan)
    eq({}, exec_lua('return _G.views'))
    eq(lines, api.nvim_buf_get_lines(fn.winbufnr(1), 0, -1, true))
    eq({ 3, 10, 3, 15 }, view_of(1))
  end)

  -- A resize clears the rows of a prompt that the shell redraws (OSC 133 `redraw=1`), from its
  -- first row, which is in history, to the bottom. The terminal clears those lines in one write, so
  -- buffer-update callbacks see a window whose top line it cleared show that line from its start,
  -- as a window of a normal buffer does after the same change (#971).
  it('keeps the view of a window below lines of history that a resize clears', function()
    command('set noequalalways winwidth=1 | vsplit | wincmd l | enew | wincmd h')
    api.nvim_win_set_width(0, 10)
    command('setlocal winfixwidth')
    local prompt = {}
    for i = 1, 7 do
      prompt[i] = ('p%d'):format(i) .. ('y'):rep(27)
    end
    api.nvim_chan_send(
      chan,
      '\027]133;A;redraw=1\027\\' .. table.concat(prompt, '\r\n') .. '\r\n$ '
    )
    -- Lines 7 and 8, the first rows of the prompt, are in history.
    retry(nil, nil, function()
      eq(prompt[7], api.nvim_buf_get_lines(0, -3, -2, true)[1])
    end)
    fn.winrestview({ topline = 12, skipcol = 10, lnum = 13, col = 0 })
    command('wincmd l')
    record_views(1)
    screen:expect([[
      {1:<<<}yyyyyyy│^         │row1:abcdefghijklmnopqrstuvwx|
      yyyyyyyyy │{1:~        }│row2:abcdefghijklmnopqrstuvwx|
      p7yyyyyyyy│{1:~        }│row3:abcdefghijklmnopqrstuvwx|
      yyyyyyyyyy│{1:~        }│row4:abcdefghijklmnopqrstuvwx|
      yyyyyyyyy │{1:~        }│row5:abcdefghijklmnopqrstuvwx|
      $         │{1:~        }│$                            |
                                      0/1               |
    ]])
    api.nvim_win_set_width(fn.win_getid(3), 31)
    screen:expect([[
                │^       │row1:abcdefghijklmnopqrstuvwx  |
                │{1:~      }│row2:abcdefghijklmnopqrstuvwx  |
                │{1:~      }│row3:abcdefghijklmnopqrstuvwx  |
      {1:~         }│{1:~      }│row4:abcdefghijklmnopqrstuvwx  |
      {1:~         }│{1:~      }│row5:abcdefghijklmnopqrstuvwx  |
      {1:~         }│{1:~      }│$                              |
                                      0/1               |
    ]])
    eq({ { 6, 14, 14, 12, 0 } }, exec_lua('return _G.views'))
    eq({ 12, 0, 13, 0 }, view_of(1))
  end)

  -- Terminal mode draws no marker over the start of the top row, so a top line that the program
  -- shortens still shows its cells after the columns scrolled off. Buffer-update callbacks see that
  -- view; the window then follows the output.
  it('keeps the view of Terminal mode while the program shortens the top line', function()
    command('set noequalalways winwidth=1 | vertical resize 10 | split | resize 2')
    feed('i')
    api.nvim_chan_send(chan, '\r\n' .. row(6))
    screen:expect([[
      fghijklmno│row1:abcdefghijklmnopqrstuvwx          |
      pqrstuvwx^ │row2:abcdefghijklmnopqrstuvwx          |
      {100:<] [-] 7/7}│row3:abcdefghijklmnopqrstuvwx          |
      row1:abcde│row4:abcdefghijklmnopqrstuvwx          |
      fghijklmno│row5:abcdefghijklmnopqrstuvwx          |
      pqrstuvwx │$                                      |
      {5:-- TERMINAL --}                  1/7               |
    ]])
    eq({ 7, 10, 7, 29 }, view())
    record_views(1)
    api.nvim_chan_send(chan, '\rrow6:abcdefg\027[K')
    screen:expect([[
      row6:abcde│row1:abcdefghijklmnopqrstuvwx          |
      fg^        │row2:abcdefghijklmnopqrstuvwx          |
      {100:<] [-] 7/7}│row3:abcdefghijklmnopqrstuvwx          |
      row1:abcde│row4:abcdefghijklmnopqrstuvwx          |
      fghijklmno│row5:abcdefghijklmnopqrstuvwx          |
      pqrstuvwx │$                                      |
      {5:-- TERMINAL --}                  1/7               |
    ]])
    eq({ { 6, 7, 7, 7, 10 } }, exec_lua('return _G.views'))
    eq({ 7, 0, 7, 12 }, view())
  end)

  -- A callback can show another buffer in the window of Terminal mode, which then has the marker
  -- of any buffer.
  it('draws the marker for another buffer in the window of Terminal mode', function()
    feed('i')
    screen:expect([[
      pqrstuvwx           │row1:abcdefghijklmnopqrstuvwx|
      row4:abcdefghijklmno│row2:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row3:abcdefghijklmnopqrstuvwx|
      row5:abcdefghijklmno│row4:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row5:abcdefghijklmnopqrstuvwx|
      $ ^                  │$                            |
      {5:-- TERMINAL --}                  6/6               |
    ]])
    command(
      [[enew | setlocal smoothscroll | call setline(1, repeat('x', 30) .. 'y') | exe "normal! $" | call winrestview({'skipcol': 20}) | redraw]]
    )
    screen:expect([[
      {1:<<<}xxxxxxx^y         │row1:abcdefghijklmnopqrstuvwx|
      {1:~                   }│row2:abcdefghijklmnopqrstuvwx|
      {1:~                   }│row3:abcdefghijklmnopqrstuvwx|
      {1:~                   }│row4:abcdefghijklmnopqrstuvwx|
      {1:~                   }│row5:abcdefghijklmnopqrstuvwx|
      {1:~                   }│$                            |
                                      1/1               |
    ]])
    eq({ 1, 20, 1, 30 }, view())
  end)

  -- Other buffers keep Neovim's rule (`changed_lines()`): a change above the top line of a window
  -- shows that line from its start.
  it('shows the whole top line of another buffer after a change above it', function()
    command('enew | setlocal smoothscroll')
    api.nvim_buf_set_lines(0, 0, -1, true, { 'a', 'b', ('x'):rep(50), 'c' })
    fn.winrestview({ topline = 3, skipcol = 20, lnum = 3, col = 45 })
    screen:expect([[
      {1:<<<}xxxxxxxxxxxxxxxxx│row1:abcdefghijklmnopqrstuvwx|
      xxxxx^xxxxx          │row2:abcdefghijklmnopqrstuvwx|
      c                   │row3:abcdefghijklmnopqrstuvwx|
      {1:~                   }│row4:abcdefghijklmnopqrstuvwx|
      {1:~                   }│row5:abcdefghijklmnopqrstuvwx|
      {1:~                   }│$                            |
                                      3/4               |
    ]])
    api.nvim_buf_set_lines(0, 0, 1, true, {})
    screen:expect([[
      xxxxxxxxxxxxxxxxxxxx│row1:abcdefghijklmnopqrstuvwx|
      xxxxxxxxxxxxxxxxxxxx│row2:abcdefghijklmnopqrstuvwx|
      xxxxx^xxxxx          │row3:abcdefghijklmnopqrstuvwx|
      c                   │row4:abcdefghijklmnopqrstuvwx|
      {1:~                   }│row5:abcdefghijklmnopqrstuvwx|
      {1:~                   }│$                            |
                                      2/3               |
    ]])
    eq({ 2, 0, 2, 45 }, view())
  end)

  it("draws the rows without 'showbreak' in Terminal mode when the view stays", function()
    api.nvim_chan_send(chan, '\r\n  aaa bbb ccc ddd eee fff ggg\r\n$ ')
    retry(nil, nil, function()
      eq(8, api.nvim_buf_line_count(0))
    end)
    command('setlocal showbreak=>>')
    fn.winrestview({ topline = 5, skipcol = 0, lnum = 8, col = 0 })
    screen:expect([[
      row5:abcdefghijklmno│row1:abcdefghijklmnopqrstuvwx|
      {1:>>}pqrstuvwx         │row2:abcdefghijklmnopqrstuvwx|
      $                   │row3:abcdefghijklmnopqrstuvwx|
        aaa bbb ccc ddd ee│row4:abcdefghijklmnopqrstuvwx|
      {1:>>}e fff ggg         │row5:abcdefghijklmnopqrstuvwx|
      ^$                   │$                            |
                                      8/8               |
    ]])
    eq({ 5, 0, 8, 0 }, view())
    feed('i')
    screen:expect([[
      row5:abcdefghijklmno│row1:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row2:abcdefghijklmnopqrstuvwx|
      $                   │row3:abcdefghijklmnopqrstuvwx|
        aaa bbb ccc ddd ee│row4:abcdefghijklmnopqrstuvwx|
      e fff ggg           │row5:abcdefghijklmnopqrstuvwx|
      $ ^                  │$                            |
      {5:-- TERMINAL --}                  8/8               |
    ]])
    eq({ 5, 0, 8, 2 }, view())
    feed([[<C-\><C-N>]])
    screen:expect([[
      row5:abcdefghijklmno│row1:abcdefghijklmnopqrstuvwx|
      {1:>>}pqrstuvwx         │row2:abcdefghijklmnopqrstuvwx|
      $                   │row3:abcdefghijklmnopqrstuvwx|
        aaa bbb ccc ddd ee│row4:abcdefghijklmnopqrstuvwx|
      {1:>>}e fff ggg         │row5:abcdefghijklmnopqrstuvwx|
      $^                   │$                            |
                                      8/8               |
    ]])
    eq({ 5, 0, 8, 1 }, view())
  end)

  it("turns off 'linebreak', 'breakindent' and 'showbreak' in Terminal mode", function()
    api.nvim_chan_send(chan, '\r\n  aaa bbb ccc ddd eee fff ggg\r\n$ ')
    command('setlocal linebreak breakindent showbreak=>>')
    screen:expect([[
      ^row1:               │row1:abcdefghijklmnopqrstuvwx|
      {1:>>}abcdefghijklmnopqr│row2:abcdefghijklmnopqrstuvwx|
      {1:>>}stuvwx            │row3:abcdefghijklmnopqrstuvwx|
      row2:               │row4:abcdefghijklmnopqrstuvwx|
      {1:>>}abcdefghijklmnopqr│row5:abcdefghijklmnopqrstuvwx|
      {1:>>}stuvwx            │$                            |
                                      1/8               |
    ]])
    local function opts()
      return eval('[&l:linebreak, &l:breakindent, &l:showbreak]')
    end
    -- The program's rows break at the window's edge, without moving words, indenting or marking.
    feed('i')
    screen:expect([[
      row5:abcdefghijklmno│row1:abcdefghijklmnopqrstuvwx|
      pqrstuvwx           │row2:abcdefghijklmnopqrstuvwx|
      $                   │row3:abcdefghijklmnopqrstuvwx|
        aaa bbb ccc ddd ee│row4:abcdefghijklmnopqrstuvwx|
      e fff ggg           │row5:abcdefghijklmnopqrstuvwx|
      $ ^                  │$                            |
      {5:-- TERMINAL --}                  8/8               |
    ]])
    eq({ 5, 0, 8, 2 }, view())
    eq({ 0, 0, 'NONE' }, opts())
    local normal_view = [[
      {1:>>}abcdefghijklmnopqr│row1:abcdefghijklmnopqrstuvwx|
      {1:>>}stuvwx            │row2:abcdefghijklmnopqrstuvwx|
      $                   │row3:abcdefghijklmnopqrstuvwx|
        aaa bbb ccc ddd   │row4:abcdefghijklmnopqrstuvwx|
      {1:>>}eee fff ggg       │row5:abcdefghijklmnopqrstuvwx|
      $^                   │$                            |
                                      8/8               |
    ]]
    feed([[<C-\><C-N>]])
    screen:expect(normal_view)
    eq({ 1, 1, '>>' }, opts())
    -- Another buffer in the window of Terminal mode has its own values, and the terminal's come
    -- back with it.
    feed('i')
    poke_eventloop()
    command('enew')
    eq({ 0, 0, '' }, opts())
    eq('n', api.nvim_get_mode().mode)
    command('buffer #')
    eq({ 1, 1, '>>' }, opts())
  end)
end)

describe(':terminal window', function()
  local screen

  before_each(function()
    clear()
    screen = tt.setup_screen()
  end)

  it('sets topline correctly #8556', function()
    skip(is_os('win'))
    -- Test has hardcoded assumptions of dimensions.
    eq(7, eval('&lines'))
    feed_data('\n\n\n') -- Add blank lines.
    -- Terminal/shell contents must exceed the height of this window.
    command('topleft 1split')
    eq('terminal', eval('&buftype'))
    feed([[i<cr>]])
    -- Check topline _while_ in terminal-mode.
    retry(nil, nil, function()
      eq(6, eval('winsaveview()["topline"]'))
    end)
  end)

  describe("with 'number'", function()
    it('wraps text', function()
      feed([[<C-\><C-N>]])
      feed([[:set numberwidth=1 number<CR>i]])
      screen:expect([[
        {121:1 }tty ready                                       |
        {121:2 }rows: 6, cols: 48                               |
        {121:3 }^                                                |
        {121:4 }                                                |
        {121:5 }                                                |
        {121:6 }                                                |
        {5:-- TERMINAL --}                                    |
      ]])
      feed_data('abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ')
      -- A line that the program printed is one line, which the window wraps as it wraps any line, so
      -- its second row has no number, where Neovim has a line for each row (#971).
      screen:expect([[
        {121:1 }tty ready                                       |
        {121:2 }rows: 6, cols: 48                               |
        {121:3 }abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUV|
        {121:  }WXYZ^                                            |
        {121:4 }                                                |
        {121:5 }                                                |
        {5:-- TERMINAL --}                                    |
      ]])

      -- numberwidth=9
      feed([[<C-\><C-N>]])
      feed([[:set numberwidth=9 number<CR>i]])
      screen:expect([[
        {121:       1 }tty ready                                |
        {121:       2 }rows: 6, cols: 48                        |
        {121:       3 }abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNO|
        {121:         }PQRSTUVWXYZrows: 6, cols: 41             |
        {121:       4 }^                                         |
        {121:       5 }                                         |
        {5:-- TERMINAL --}                                    |
      ]])
      feed_data(' abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ')
      screen:expect([[
        {121:       1 }tty ready                                |
        {121:       2 }rows: 6, cols: 48                        |
        {121:       3 }abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNO|
        {121:         }PQRSTUVWXYZrows: 6, cols: 41             |
        {121:       4 } abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMN|
        {121:         }OPQRSTUVWXYZ^                             |
        {5:-- TERMINAL --}                                    |
      ]])
    end)
  end)

  describe("with 'statuscolumn'", function()
    it('wraps text', function()
      command([[set number statuscolumn=++%l\ \ ]])
      screen:expect([[
        {121:++1  }tty ready                                    |
        {121:++2  }rows: 6, cols: 45                            |
        {121:++3  }^                                             |
        {121:++4  }                                             |
        {121:++5  }                                             |
        {121:++6  }                                             |
        {5:-- TERMINAL --}                                    |
      ]])
      feed_data('\n\n\n\n\nabcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ')
      -- A line that the program printed is one line, which the window wraps as it wraps any line, so
      -- its second row has no number, where Neovim has a line for each row (#971).
      screen:expect([[
        {121:++4  }                                             |
        {121:++5  }                                             |
        {121:++6  }                                             |
        {121:++7  }                                             |
        {121:++8  }abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRS|
        {121:++   }TUVWXYZ^                                      |
        {5:-- TERMINAL --}                                    |
      ]])
      feed_data('\nabcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ')
      screen:expect([[
        {121:++6  }                                             |
        {121:++7  }                                             |
        {121:++8  }abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRS|
        {121:++   }TUVWXYZ                                      |
        {121:++9  }abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRS|
        {121:++   }TUVWXYZ^                                      |
        {5:-- TERMINAL --}                                    |
      ]])
      -- Line 10, which Neovim reaches with the text above, widens the number, so the terminal
      -- gets narrower.
      feed_data('\n')
      screen:expect([[
        {121:++ 8  }abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQR|
        {121:++    }STUVWXYZ                                    |
        {121:++ 9  }abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQR|
        {121:++    }STUVWXYZ                                    |
        {121:++10  }rows: 6, cols: 44                           |
        {121:++11  }^                                            |
        {5:-- TERMINAL --}                                    |
      ]])
    end)
  end)

  describe("with 'colorcolumn'", function()
    before_each(function()
      feed([[<C-\><C-N>]])
      screen:expect([[
        tty ready                                         |
        ^                                                  |
                                                          |*5
      ]])
      feed(':set colorcolumn=20<CR>i')
    end)

    it('wont show the color column', function()
      screen:expect([[
        tty ready                                         |
        ^                                                  |
                                                          |*4
        {5:-- TERMINAL --}                                    |
      ]])
    end)
  end)

  describe('with fold set', function()
    before_each(function()
      feed([[<C-\><C-N>:set foldenable foldmethod=manual<CR>i]])
      feed_data({ 'line1', 'line2', 'line3', 'line4', '' })
      screen:expect([[
        tty ready                                         |
        line1                                             |
        line2                                             |
        line3                                             |
        line4                                             |
        ^                                                  |
        {5:-- TERMINAL --}                                    |
      ]])
    end)

    -- Not in Neovim, which never folds a terminal buffer: the window shows the fold, and Terminal
    -- mode shows the lines unfolded (#934).
    it('shows folds, but not in Terminal mode', function()
      screen:add_extra_attr_ids({
        [100] = { background = 248, foreground = 4 },
        [101] = { foreground = 12 },
      })
      feed([[<C-\><C-N>ggvGzf]])
      local folded = [[
        {100:^+--  6 lines: tty ready···························}|
        {101:~                                                 }|*5
                                                          |
      ]]
      screen:expect(folded)
      feed('i')
      screen:expect([[
        tty ready                                         |
        line1                                             |
        line2                                             |
        line3                                             |
        line4                                             |
        ^                                                  |
        {5:-- TERMINAL --}                                    |
      ]])
      feed([[<C-\><C-N>]])
      screen:expect(folded)
    end)
  end)

  it('redrawn when restoring cursorline/column', function()
    screen:set_default_attr_ids({
      [1] = { bold = true },
      [2] = { foreground = 130 },
      [3] = { foreground = 130, underline = true },
      [12] = { underline = true },
      [19] = { background = 7 },
    })

    feed([[<C-\><C-N>]])
    command('setlocal cursorline')
    screen:expect([[
      tty ready                                         |
      {12:^                                                  }|
                                                        |*5
    ]])
    feed('i')
    screen:expect([[
      tty ready                                         |
      ^                                                  |
                                                        |*4
      {1:-- TERMINAL --}                                    |
    ]])
    feed([[<C-\><C-N>]])
    screen:expect([[
      tty ready                                         |
      {12:^                                                  }|
                                                        |*5
    ]])

    command('setlocal number')
    screen:expect([[
      {2:  1 }tty ready                                     |
      {3:  2 }{12:^rows: 6, cols: 46                             }|
      {2:  3 }                                              |
      {2:  4 }                                              |
      {2:  5 }                                              |
      {2:  6 }                                              |
                                                        |
    ]])
    feed('i')
    screen:expect([[
      {2:  1 }tty ready                                     |
      {2:  2 }rows: 6, cols: 46                             |
      {3:  3 }^                                              |
      {2:  4 }                                              |
      {2:  5 }                                              |
      {2:  6 }                                              |
      {1:-- TERMINAL --}                                    |
    ]])
    feed([[<C-\><C-N>]])
    screen:expect([[
      {2:  1 }tty ready                                     |
      {2:  2 }rows: 6, cols: 46                             |
      {3:  3 }{12:^                                              }|
      {2:  4 }                                              |
      {2:  5 }                                              |
      {2:  6 }                                              |
                                                        |
    ]])

    command('setlocal nonumber nocursorline cursorcolumn')
    screen:expect([[
      {19:t}ty ready                                         |
      {19:r}ows: 6, cols: 46                                 |
      ^rows: 6, cols: 50                                 |
      {19: }                                                 |*3
                                                        |
    ]])
    feed('i')
    screen:expect([[
      tty ready                                         |
      rows: 6, cols: 46                                 |
      rows: 6, cols: 50                                 |
      ^                                                  |
                                                        |*2
      {1:-- TERMINAL --}                                    |
    ]])
    feed([[<C-\><C-N>]])
    screen:expect([[
      {19:t}ty ready                                         |
      {19:r}ows: 6, cols: 46                                 |
      {19:r}ows: 6, cols: 50                                 |
      ^                                                  |
      {19: }                                                 |*2
                                                        |
    ]])
  end)

  it('redraws cursor info in terminal mode', function()
    command('file AMOGUS | set laststatus=2 ruler')
    screen:expect([[
      tty ready                                         |
      rows: 5, cols: 50                                 |
      ^                                                  |
                                                        |*2
      {120:AMOGUS [-]                      3,0-1          All}|
      {5:-- TERMINAL --}                                    |
    ]])
    feed_data('you are the imposter')
    screen:expect([[
      tty ready                                         |
      rows: 5, cols: 50                                 |
      you are the imposter^                              |
                                                        |*2
      {120:AMOGUS [-]                      3,21           All}|
      {5:-- TERMINAL --}                                    |
    ]])
    feed([[<C-\><C-N>]])
    screen:expect([[
      tty ready                                         |
      rows: 5, cols: 50                                 |
      you are the imposte^r                              |
                                                        |*2
      {120:AMOGUS [-]                      3,20           All}|
                                                        |
    ]])
  end)

  it('redraws stale statuslines and mode when not updating screen', function()
    -- On Windows, ConPTY can end the size line that tty-test prints after the split with spaces up
    -- to the terminal's width, 25 columns, depending on when the line arrives. The terminal keeps
    -- them, so with 'wrap' the line takes two rows in the 24-column window, which then doesn't show
    -- the last line, and its ruler says "Top" (see "keeps spaces written at the end of a line" in
    -- the #943 tests). This test is about statuslines, so it keeps Neovim's 'nowrap'.
    command('file foo | set ruler | setlocal nowrap | vsplit')
    screen:expect([[
      tty ready                │tty ready               |
      rows: 5, cols: 25        │rows: 5, cols: 25       |
      ^                         │                        |
                               │                        |*2
      {120:<o [-] 3,0-1          All }{119:< [-] 2,0-1          All}|
      {5:-- TERMINAL --}                                    |
    ]])
    command("call win_execute(win_getid(winnr('#')), 'call cursor(1, 1)')")
    screen:expect([[
      tty ready                │tty ready               |
      rows: 5, cols: 25        │rows: 5, cols: 25       |
      ^                         │                        |
                               │                        |*2
      {120:<o [-] 3,0-1          All }{119:< [-] 1,1            All}|
      {5:-- TERMINAL --}                                    |
    ]])
    command('echo ""')
    screen:expect_unchanged()
  end)

  it('has correct topline if scrolled by events', function()
    local lines = {}
    for i = 1, 10 do
      table.insert(lines, 'cool line ' .. i)
    end
    feed_data(lines)
    feed_csi('1;1H') -- Cursor to 1,1 (after any scrollback)

    -- :sleep (with leeway) until the refresh_terminal uv timer event triggers before we move the
    -- cursor. Check that the next terminal_check tails topline correctly.
    command('set ruler | sleep 20m | call nvim_win_set_cursor(0, [1, 0])')
    screen:expect([[
      ^cool line 5                                       |
      cool line 6                                       |
      cool line 7                                       |
      cool line 8                                       |
      cool line 9                                       |
      cool line 10                                      |
      {5:-- TERMINAL --}                  6,1            Bot|
    ]])
    command('call nvim_win_set_cursor(0, [1, 0])')
    screen:expect_unchanged()

    feed_csi('2;5H') -- Cursor to 2,5 (after any scrollback)
    screen:expect([[
      cool line 5                                       |
      cool^ line 6                                       |
      cool line 7                                       |
      cool line 8                                       |
      cool line 9                                       |
      cool line 10                                      |
      {5:-- TERMINAL --}                  7,5            Bot|
    ]])
    -- Check topline correct after leaving terminal mode.
    -- The new cursor position is one column left of the terminal's actual cursor position.
    command('stopinsert | call nvim_win_set_cursor(0, [1, 0])')
    screen:expect([[
      cool line 5                                       |
      coo^l line 6                                       |
      cool line 7                                       |
      cool line 8                                       |
      cool line 9                                       |
      cool line 10                                      |
                                      7,4            Bot|
    ]])
  end)

  it('updates terminal size', function()
    skip(is_os('win'), "Windows doesn't show all lines?")
    screen:set_default_attr_ids({
      [1] = { reverse = true },
      [2] = { background = 225, foreground = Screen.colors.Gray0 },
      [3] = { bold = true },
      [4] = { foreground = 12 },
      [5] = { reverse = true, bold = true },
      [17] = { background = 2, foreground = Screen.colors.Grey0 },
      [18] = { background = 2, foreground = 8 },
      [19] = { underline = true, foreground = Screen.colors.Grey0, background = 7 },
      [20] = { underline = true, foreground = 5, background = 7 },
    })

    command('file foo | vsplit')
    screen:expect([[
      tty ready                │tty ready               |
      rows: 5, cols: 25        │rows: 5, cols: 25       |
      ^                         │                        |
                               │                        |*2
      {17:foo [-]                   }{18:foo [-]                 }|
      {3:-- TERMINAL --}                                    |
    ]])
    command('tab split')
    screen:expect([[
      {19: }{20:2}{19: foo }{3: foo }{1:                                     }{19:X}|
      tty ready                                         |
      rows: 5, cols: 25                                 |
      rows: 5, cols: 50                                 |
      ^                                                  |
                                                        |
      {3:-- TERMINAL --}                                    |
    ]])

    command('quit | botright split')
    -- NOTE: right window's cursor not on the last line, so it's not tailing.
    screen:expect([[
      rows: 5, cols: 50        │rows: 5, cols: 25       |
      rows: 2, cols: 50        │rows: 5, cols: 50       |
      {18:foo [-]                   foo [-]                 }|
      rows: 2, cols: 50                                 |
      ^                                                  |
      {17:foo [-]                                           }|
      {3:-- TERMINAL --}                                    |
    ]])
    command('quit')
    screen:expect([[
      rows: 5, cols: 25        │tty ready               |
      rows: 5, cols: 50        │rows: 5, cols: 25       |
      rows: 2, cols: 50        │rows: 5, cols: 50       |
      rows: 5, cols: 25        │rows: 2, cols: 50       |
      ^                         │rows: 5, cols: 25       |
      {17:foo [-]                   }{18:foo [-]                 }|
      {3:-- TERMINAL --}                                    |
    ]])
    command('call nvim_open_win(0, 0, #{relative: "editor", row: 0, col: 0, width: 40, height: 3})')
    screen:expect([[
      {2:rows: 5, cols: 25                       }          |
      {2:rows: 5, cols: 40                       } 25       |
      {2:                                        } 50       |
      rows: 5, cols: 40        │rows: 2, cols: 50       |
      ^                         │rows: 5, cols: 25       |
      {17:foo [-]                   }{18:foo [-]                 }|
      {3:-- TERMINAL --}                                    |
    ]])
    command('fclose!')
    screen:expect([[
      rows: 2, cols: 50        │tty ready               |
      rows: 5, cols: 25        │rows: 5, cols: 25       |
      rows: 5, cols: 40        │rows: 5, cols: 50       |
      rows: 5, cols: 25        │rows: 2, cols: 50       |
      ^                         │rows: 5, cols: 25       |
      {17:foo [-]                   }{18:foo [-]                 }|
      {3:-- TERMINAL --}                                    |
    ]])
    command('tab split')
    screen:expect([[
      {19: }{20:2}{19: foo }{3: foo }{1:                                     }{19:X}|
      rows: 5, cols: 25                                 |
      rows: 5, cols: 40                                 |
      rows: 5, cols: 25                                 |
      rows: 5, cols: 50                                 |
      ^                                                  |
      {3:-- TERMINAL --}                                    |
    ]])
    command('tabfirst | tabonly')
    screen:expect([[
      rows: 5, cols: 40        │tty ready               |
      rows: 5, cols: 25        │rows: 5, cols: 25       |
      rows: 5, cols: 50        │rows: 5, cols: 50       |
      rows: 5, cols: 25        │rows: 2, cols: 50       |
      ^                         │rows: 5, cols: 25       |
      {17:foo [-]                   }{18:foo [-]                 }|
      {3:-- TERMINAL --}                                    |
    ]])

    -- Sizing logic should only consider the final buffer shown in a window, even if autocommands
    -- changed it at the last moment.
    exec_lua(function()
      vim.g.fired = 0
      vim.api.nvim_create_autocmd('BufHidden', {
        callback = function(ev)
          vim.api.nvim_win_set_buf(vim.fn.win_findbuf(ev.buf)[1], vim.fn.bufnr('foo'))
          vim.g.fired = vim.g.fired + 1
          return vim.g.fired == 2
        end,
      })
    end)
    command('botright new')
    screen:expect([[
      rows: 2, cols: 25        │rows: 5, cols: 25       |
                               │rows: 5, cols: 50       |
      {18:foo [-]                   foo [-]                 }|
      ^                                                  |
      {4:~                                                 }|
      {5:[No Name]                                         }|
                                                        |
    ]])
    command('quit')
    eq(1, eval('g:fired'))
    screen:expect([[
      rows: 5, cols: 50        │tty ready               |
      rows: 5, cols: 25        │rows: 5, cols: 25       |
      rows: 2, cols: 25        │rows: 5, cols: 50       |
      rows: 5, cols: 25        │rows: 2, cols: 50       |
      ^                         │rows: 5, cols: 25       |
      {17:foo [-]                   }{18:foo [-]                 }|
                                                        |
    ]])
    -- Check it doesn't use the size of the closed window in the other tab page; size should only
    -- change via the :wincmd below. Hide tabline so it doesn't affect sizes.
    command('set showtabline=0 | tabnew | tabprevious | wincmd > | tabonly')
    eq(2, eval('g:fired'))
    screen:expect([[
      rows: 5, cols: 25         │tty ready              |
      rows: 2, cols: 25         │rows: 5, cols: 25      |
      rows: 5, cols: 25         │rows: 5, cols: 50      |
      rows: 5, cols: 26         │rows: 2, cols: 50      |
      ^                          │rows: 5, cols: 25      |
      {17:foo [-]                    }{18:foo [-]                }|
                                                        |
    ]])
    n.expect([[
      tty ready
      rows: 5, cols: 25
      rows: 5, cols: 50
      rows: 2, cols: 50
      rows: 5, cols: 25
      rows: 5, cols: 40
      rows: 5, cols: 25
      rows: 5, cols: 50
      rows: 5, cols: 25
      rows: 2, cols: 25
      rows: 5, cols: 25
      rows: 5, cols: 26
      ]])
  end)

  it('restores window options when switching terminals', function()
    -- Make this a screen test to also check for proper redrawing.
    screen:set_default_attr_ids({
      [1] = { bold = true },
      [2] = { foreground = Screen.colors.Gray0, background = 7, underline = true },
      [3] = { foreground = 5, background = 7, underline = true },
      [4] = { reverse = true },
      [5] = { bold = true, foreground = 5 },
      [6] = { foreground = 12 },
      [7] = { reverse = true, bold = true },
      [12] = { underline = true },
      [17] = { foreground = Screen.colors.Gray0, background = 2 },
      [18] = { foreground = 8, background = 2 },
      [19] = { background = 7 },
    })

    feed([[<C-\><C-N>]])
    -- On Windows, ConPTY can end the size line that tty-test prints after the resize with spaces up
    -- to the terminal's width, 25 columns, depending on when the line arrives. The terminal keeps
    -- them, so with 'wrap' the line takes two rows in the 24-column window (see "keeps spaces
    -- written at the end of a line" in the #943 tests). This test is about other options, so it
    -- keeps Neovim's 'nowrap'.
    command([[
      file foo
      setlocal cursorline nowrap
      vsplit
      setlocal nocursorline cursorcolumn cursorlineopt=number
    ]])
    screen:expect([[
      {19:t}ty ready                │tty ready               |
      ^rows: 5, cols: 25        │{12:rows: 5, cols: 25       }|
      {19: }                        │                        |*3
      {17:foo [-]                   }{18:foo [-]                 }|
                                                        |
    ]])

    feed('i')
    screen:expect([[
      tty ready                │tty ready               |
      rows: 5, cols: 25        │{12:rows: 5, cols: 25       }|
      ^                         │                        |
                               │                        |*2
      {17:foo [-]                   }{18:foo [-]                 }|
      {1:-- TERMINAL --}                                    |
    ]])
    command('wincmd p')
    screen:expect([[
      {19:t}ty ready                │tty ready               |
      {19:r}ows: 5, cols: 25        │rows: 5, cols: 25       |
                               │^                        |
      {19: }                        │                        |*2
      {18:foo [-]                   }{17:foo [-]                 }|
      {1:-- TERMINAL --}                                    |
    ]])
    feed([[<C-\><C-N>]])
    screen:expect([[
      {19:t}ty ready                │tty ready               |
      {19:r}ows: 5, cols: 25        │rows: 5, cols: 25       |
                               │{12:^                        }|
      {19: }                        │                        |*2
      {18:foo [-]                   }{17:foo [-]                 }|
                                                        |
    ]])

    -- Ensure things work when switching tabpages.
    command('tab split | setlocal cursorline cursorcolumn')
    screen:expect([[
      {2: }{3:2}{2: foo }{1: foo }{4:                                     }{2:X}|
      {19:t}ty ready                                         |
      {19:r}ows: 5, cols: 25                                 |
      {12:^rows: 5, cols: 50                                 }|
      {19: }                                                 |*2
                                                        |
    ]])
    feed('i')
    screen:expect([[
      {2: }{3:2}{2: foo }{1: foo }{4:                                     }{2:X}|
      tty ready                                         |
      rows: 5, cols: 25                                 |
      rows: 5, cols: 50                                 |
      ^                                                  |
                                                        |
      {1:-- TERMINAL --}                                    |
    ]])
    command('tabprevious')
    screen:expect([[
      {1: }{5:2}{1: foo }{2: foo }{4:                                     }{2:X}|
      {19:r}ows: 5, cols: 25        │rows: 5, cols: 25       |
      rows: 5, cols: 50        │rows: 5, cols: 50       |
      {19: }                        │^                        |
      {19: }                        │                        |
      {18:foo [-]                   }{17:foo [-]                 }|
      {1:-- TERMINAL --}                                    |
    ]])
    feed([[<C-\><C-N>]])
    screen:expect([[
      {1: }{5:2}{1: foo }{2: foo }{4:                                     }{2:X}|
      {19:r}ows: 5, cols: 25        │rows: 5, cols: 25       |
      rows: 5, cols: 50        │rows: 5, cols: 50       |
      {19: }                        │{12:^                        }|
      {19: }                        │                        |
      {18:foo [-]                   }{17:foo [-]                 }|
                                                        |
    ]])
    command('tabnext')
    screen:expect([[
      {2: }{3:2}{2: foo }{1: foo }{4:                                     }{2:X}|
      {19:t}ty ready                                         |
      {19:r}ows: 5, cols: 25                                 |
      {19:r}ows: 5, cols: 50                                 |
      {12:^                                                  }|
      {19: }                                                 |
                                                        |
    ]])

    -- Closing windows shouldn't break things.
    command('tabprevious')
    feed('i')
    screen:expect([[
      {1: }{5:2}{1: foo }{2: foo }{4:                                     }{2:X}|
      {19:r}ows: 5, cols: 25        │rows: 5, cols: 25       |
      rows: 5, cols: 50        │rows: 5, cols: 50       |
      {19: }                        │^                        |
      {19: }                        │                        |
      {18:foo [-]                   }{17:foo [-]                 }|
      {1:-- TERMINAL --}                                    |
    ]])
    command('quit')
    screen:expect([[
      {1: foo }{2: foo }{4:                                       }{2:X}|
      tty ready                                         |
      rows: 5, cols: 25                                 |
      rows: 5, cols: 50                                 |
      ^                                                  |
                                                        |
      {1:-- TERMINAL --}                                    |
    ]])
    feed([[<C-\><C-N>]])
    screen:expect([[
      {1: foo }{2: foo }{4:                                       }{2:X}|
      {19:t}ty ready                                         |
      {19:r}ows: 5, cols: 25                                 |
      {19:r}ows: 5, cols: 50                                 |
      ^                                                  |
      {19: }                                                 |
                                                        |
    ]])

    -- Switching to a non-terminal.
    command('vnew')
    feed([[<C-W>pi]])
    screen:expect([[
      {1: }{5:2}{1: foo }{2: foo }{4:                                     }{2:X}|
                               │rows: 5, cols: 25       |
      {6:~                        }│rows: 5, cols: 50       |
      {6:~                        }│^                        |
      {6:~                        }│                        |
      {4:[No Name]                 }{17:foo [-]                 }|
      {1:-- TERMINAL --}                                    |
    ]])
    command('wincmd p')
    screen:expect([[
      {1: }{5:2}{1: [No Name] }{2: foo }{4:                               }{2:X}|
      ^                         │{19:r}ows: 5, cols: 25       |
      {6:~                        }│{19:r}ows: 5, cols: 50       |
      {6:~                        }│                        |
      {6:~                        }│{19: }                       |
      {7:[No Name]                 }{18:foo [-]                 }|
                                                        |
    ]])

    command('wincmd l | enew | setlocal cursorline nocursorcolumn')
    screen:expect([[
      {1: }{5:2}{1: [No Name] }{2: foo }{4:                               }{2:X}|
                               │{12:^                        }|
      {6:~                        }│{6:~                       }|*3
      {4:[No Name]                 }{7:[No Name]               }|
                                                        |
    ]])
    command('buffer # | startinsert')
    screen:expect([[
      {1: }{5:2}{1: foo }{2: foo }{4:                                     }{2:X}|
                               │rows: 5, cols: 25       |
      {6:~                        }│rows: 5, cols: 50       |
      {6:~                        }│^                        |
      {6:~                        }│                        |
      {4:[No Name]                 }{17:foo [-]                 }|
      {1:-- TERMINAL --}                                    |
    ]])
    -- Switching to another buffer shouldn't change window options there. #37484
    command('buffer # | call setline(1, ["aaa", "bbb", "ccc"]) | normal! jl')
    screen:expect([[
      {1: }{5:2}{1:+ [No Name] }{2: foo }{4:                              }{2:X}|
                               │aaa                     |
      {6:~                        }│{12:b^bb                     }|
      {6:~                        }│ccc                     |
      {6:~                        }│{6:~                       }|
      {4:[No Name]                 }{7:[No Name] [+]           }|
                                                        |
    ]])
    -- Window options are restored when switching back to the terminal buffer.
    command('buffer #')
    screen:expect([[
      {1: }{5:2}{1: foo }{2: foo }{4:                                     }{2:X}|
                               │{19:r}ows: 5, cols: 25       |
      {6:~                        }│{19:r}ows: 5, cols: 50       |
      {6:~                        }│^                        |
      {6:~                        }│{19: }                       |
      {4:[No Name]                 }{17:foo [-]                 }|
                                                        |
    ]])
    -- 'cursorlineopt' should still be "number".
    eq('number', eval('&l:cursorlineopt'))
  end)

  it('not unnecessarily redrawn by events', function()
    eq('t', eval('mode()'))
    exec_lua(function()
      _G.redraws = {}
      local ns = vim.api.nvim_create_namespace('test')
      vim.api.nvim_set_decoration_provider(ns, {
        on_start = function()
          table.insert(_G.redraws, 'start')
        end,
        on_win = function(_, win)
          table.insert(_G.redraws, 'win ' .. win)
        end,
        on_end = function()
          table.insert(_G.redraws, 'end')
        end,
      })
      -- Setting a decoration provider typically causes an initial redraw.
      vim.cmd.redraw()
      _G.redraws = {}
    end)

    -- The event we sent above to set up the test shouldn't have caused a redraw.
    -- For good measure, also poke the event loop.
    poke_eventloop()
    eq({}, exec_lua('return _G.redraws'))

    -- Redraws if we do something useful, of course.
    feed_data('foo')
    screen:expect { any = 'foo' }
    eq({ 'start', 'win 1000', 'end' }, exec_lua('return _G.redraws'))
  end)
end)

describe(':terminal with multigrid', function()
  local screen

  before_each(function()
    clear()
    screen = tt.setup_screen(0, nil, 50, nil, { ext_multigrid = true })
  end)

  it('resizes to requested size', function()
    screen:expect([[
    ## grid 1
      [2:--------------------------------------------------]|*6
      [3:--------------------------------------------------]|
    ## grid 2
      tty ready                                         |
      ^                                                  |
                                                        |*4
    ## grid 3
      {5:-- TERMINAL --}                                    |
    ]])

    screen:try_resize_grid(2, 20, 10)
    if is_os('win') then
      screen:expect { any = 'rows: 10, cols: 20' }
    else
      screen:expect([[
      ## grid 1
        [2:--------------------------------------------------]|*6
        [3:--------------------------------------------------]|
      ## grid 2
        tty ready           |
        rows: 10, cols: 20  |
        ^                    |
                            |*7
      ## grid 3
        {5:-- TERMINAL --}                                    |
      ]])
    end

    screen:try_resize_grid(2, 70, 3)
    if is_os('win') then
      screen:expect { any = 'rows: 3, cols: 70' }
    else
      screen:expect([[
      ## grid 1
        [2:--------------------------------------------------]|*6
        [3:--------------------------------------------------]|
      ## grid 2
        rows: 10, cols: 20                                                    |
        rows: 3, cols: 70                                                     |
        ^                                                                      |
      ## grid 3
        {5:-- TERMINAL --}                                    |
      ]])
    end

    screen:try_resize_grid(2, 0, 0)
    if is_os('win') then
      screen:expect { any = 'rows: 6, cols: 50' }
    else
      screen:expect([[
      ## grid 1
        [2:--------------------------------------------------]|*6
        [3:--------------------------------------------------]|
      ## grid 2
        tty ready                                         |
        rows: 10, cols: 20                                |
        rows: 3, cols: 70                                 |
        rows: 6, cols: 50                                 |
        ^                                                  |
                                                          |
      ## grid 3
        {5:-- TERMINAL --}                                    |
      ]])
    end
  end)
end)

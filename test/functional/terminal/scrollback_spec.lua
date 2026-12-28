local t = require('test.testutil')
local n = require('test.functional.testnvim')()
local Screen = require('test.functional.ui.screen')
local tt = require('test.functional.testterm')

local describe, it, before_each, setup, teardown =
  t.describe, t.it, t.before_each, t.setup, t.teardown
local clear, eq, neq = n.clear, t.eq, t.neq
local feed, testprg = n.feed, n.testprg
local fn = n.fn
local eval = n.eval
local command = n.command
local poke_eventloop = n.poke_eventloop
local retry = t.retry
local api = n.api
local feed_data = tt.feed_data
local pcall_err = t.pcall_err
local exec_lua = n.exec_lua
local assert_alive = n.assert_alive
local skip = t.skip
local is_os = t.is_os

local function test_terminal_scrollback(hide_curbuf)
  local screen --- @type test.functional.ui.screen
  local buf --- @type integer
  local chan --- @type integer
  local otherbuf --- @type integer
  local restore_terminal_mode --- @type boolean?
  local save_feed_data = feed_data

  local function may_hide_curbuf()
    if hide_curbuf then
      eq(nil, restore_terminal_mode)
      restore_terminal_mode = vim.startswith(api.nvim_get_mode().mode, 't')
      api.nvim_set_current_buf(otherbuf)
    end
  end

  local function may_restore_curbuf()
    if hide_curbuf then
      neq(nil, restore_terminal_mode)
      eq(buf, fn.bufnr('#'))
      feed('<C-^>') -- "view" in 'jumpoptions' applies to this
      if restore_terminal_mode then
        feed('i')
      else
        -- Cursor position was restored from wi_mark, not b_last_cursor.
        -- Check that b_last_cursor and wi_mark are the same.
        --- @type integer[], integer[]
        local last_cursor, restored_cursor = unpack(exec_lua(function()
          -- Get these two positions on the same RPC call.
          return { vim.fn.getpos([['"]]), vim.fn.getpos('.') }
        end))
        if last_cursor[2] > 0 then
          eq(restored_cursor, last_cursor)
        else
          eq({ 0, 0, 0, 0 }, last_cursor)
          eq({ 0, 1, 1, 0 }, restored_cursor)
        end
      end
      restore_terminal_mode = nil
    end
  end

  setup(function()
    feed_data = function(data)
      may_hide_curbuf()
      api.nvim_chan_send(chan, data)
      may_restore_curbuf()
    end
  end)

  teardown(function()
    feed_data = save_feed_data
  end)

  --- @param prefix string
  --- @param start integer
  --- @param stop integer
  local function feed_lines(prefix, start, stop)
    may_hide_curbuf()
    local data = ''
    for i = start, stop do
      data = data .. prefix .. tostring(i) .. '\n'
    end
    api.nvim_chan_send(chan, data)
    retry(nil, 1000, function()
      eq({ prefix .. tostring(stop), '' }, api.nvim_buf_get_lines(buf, -3, -1, true))
    end)
    may_restore_curbuf()
  end

  local function try_resize(width, height)
    may_hide_curbuf()
    screen:try_resize(width, height)
    may_restore_curbuf()
  end

  before_each(function()
    clear()
    command('set nostartofline jumpoptions+=view')
    screen = tt.setup_screen(nil, nil, 30)
    buf = api.nvim_get_current_buf()
    chan = api.nvim_get_option_value('channel', { buf = buf })
    otherbuf = hide_curbuf and api.nvim_create_buf(true, false) or nil
    restore_terminal_mode = nil
  end)

  describe('when the limit is exceeded', function()
    before_each(function()
      feed_lines('line', 1, 30)
      screen:expect([[
        line26                        |
        line27                        |
        line28                        |
        line29                        |
        line30                        |
        ^                              |
        {5:-- TERMINAL --}                |
      ]])
      eq(16, api.nvim_buf_line_count(0))
    end)

    it('will delete extra lines at the top', function()
      feed('<c-\\><c-n>gg')
      screen:expect([[
        ^line16                        |
        line17                        |
        line18                        |
        line19                        |
        line20                        |
        line21                        |
                                      |
      ]])
    end)

    describe('and cursor on non-last row in screen', function()
      before_each(function()
        feed([[<C-\><C-N>M$]])
        fn.setpos("'m", { 0, 13, 4, 0 })
        local ns = api.nvim_create_namespace('test')
        api.nvim_buf_set_extmark(0, ns, 12, 0, { end_col = 6, hl_group = 'ErrorMsg' })
        screen:expect([[
          line26                        |
          line27                        |
          {101:line2^8}                        |
          line29                        |
          line30                        |
                                        |*2
        ]])
      end)

      it("outputting fewer than 'scrollback' lines", function()
        feed_lines('new_line', 1, 6)
        screen:expect([[
          line26                        |
          line27                        |
          {101:line2^8}                        |
          line29                        |
          line30                        |
          new_line1                     |
                                        |
        ]])
        eq({ 0, 7, 4, 0 }, fn.getpos("'m"))
        eq({ 0, 7, 6, 0 }, fn.getpos('.'))
      end)

      it("outputting more than 'scrollback' lines", function()
        feed_lines('new_line', 1, 11)
        screen:expect([[
          line27                        |
          {101:line2^8}                        |
          line29                        |
          line30                        |
          new_line1                     |
          new_line2                     |
                                        |
        ]])
        eq({ 0, 2, 4, 0 }, fn.getpos("'m"))
        eq({ 0, 2, 6, 0 }, fn.getpos('.'))
      end)

      it('outputting more lines than whole buffer', function()
        feed_lines('new_line', 1, 20)
        screen:expect([[
          ^new_line6                     |
          new_line7                     |
          new_line8                     |
          new_line9                     |
          new_line10                    |
          new_line11                    |
                                        |
        ]])
        eq({ 0, 0, 0, 0 }, fn.getpos("'m"))
        eq({ 0, 1, 1, 0 }, fn.getpos('.'))
      end)

      it('clearing scrollback with ED 3', function()
        feed_data('\027[3J')
        screen:expect_unchanged(hide_curbuf)
        -- Wait for the terminal refresh, which does not change the screen.
        retry(nil, nil, function()
          eq({ 0, 3, 4, 0 }, fn.getpos("'m"))
        end)
        eq({ 0, 3, 6, 0 }, fn.getpos('.'))
        feed('gg')
        screen:expect([[
          line2^6                        |
          line27                        |
          {101:line28}                        |
          line29                        |
          line30                        |
                                        |*2
        ]])
      end)

      it('clearing scrollback with ED 3 and outputting lines', function()
        feed_data('\027[3J' .. 'new_line1\nnew_line2\nnew_line3')
        screen:expect([[
          line26                        |
          line27                        |
          {101:line2^8}                        |
          line29                        |
          line30                        |
          new_line1                     |
                                        |
        ]])
        eq({ 0, 3, 4, 0 }, fn.getpos("'m"))
        eq({ 0, 3, 6, 0 }, fn.getpos('.'))
      end)

      it('clearing scrollback with ED 3 between outputting lines', function()
        skip(is_os('win'), 'FIXME: wrong behavior on Windows, ConPTY bug?')
        feed_data('line31\nline32\n' .. '\027[3J' .. 'new_line1\nnew_line2')
        screen:expect([[
          {101:line2^8}                        |
          line29                        |
          line30                        |
          line31                        |
          line32                        |
          new_line1                     |
                                        |
        ]])
        eq({ 0, 1, 4, 0 }, fn.getpos("'m"))
        eq({ 0, 1, 6, 0 }, fn.getpos('.'))
      end)
    end)

    describe('and cursor on scrollback row #12651', function()
      before_each(function()
        feed([[<C-\><C-N>Hk$]])
        fn.setpos("'m", { 0, 10, 4, 0 })
        local ns = api.nvim_create_namespace('test')
        api.nvim_buf_set_extmark(0, ns, 9, 0, { end_col = 6, hl_group = 'ErrorMsg' })
        screen:expect([[
          {101:line2^5}                        |
          line26                        |
          line27                        |
          line28                        |
          line29                        |
          line30                        |
                                        |
        ]])
      end)

      it("outputting fewer than 'scrollback' lines", function()
        feed_lines('new_line', 1, 6)
        screen:expect_unchanged(hide_curbuf)
        eq({ 0, 4, 4, 0 }, fn.getpos("'m"))
        eq({ 0, 4, 6, 0 }, fn.getpos('.'))
      end)

      it("outputting more than 'scrollback' lines", function()
        feed_lines('new_line', 1, 11)
        screen:expect([[
          ^line27                        |
          line28                        |
          line29                        |
          line30                        |
          new_line1                     |
          new_line2                     |
                                        |
        ]])
        eq({ 0, 0, 0, 0 }, fn.getpos("'m"))
        eq({ 0, 1, 1, 0 }, fn.getpos('.'))
      end)
    end)

    it('changing window height does not duplicate lines', function()
      -- XXX: Can't test this reliably on Windows unless the cursor is _moved_
      --      by the resize. http://docs.libuv.org/en/v1.x/signal.html
      --      See also: https://github.com/rprichard/winpty/issues/110
      skip(is_os('win'))
      try_resize(screen._width, screen._height + 4)
      screen:expect([[
        line23                        |
        line24                        |
        line25                        |
        line26                        |
        line27                        |
        line28                        |
        line29                        |
        line30                        |
        rows: 10, cols: 30            |
        ^                              |
        {5:-- TERMINAL --}                |
      ]])
      eq(17, api.nvim_buf_line_count(0))
      try_resize(screen._width, screen._height - 2)
      screen:expect([[
        line26                        |
        line27                        |
        line28                        |
        line29                        |
        line30                        |
        rows: 10, cols: 30            |
        rows: 8, cols: 30             |
        ^                              |
        {5:-- TERMINAL --}                |
      ]])
      eq(18, api.nvim_buf_line_count(0))
      try_resize(screen._width, screen._height - 3)
      screen:expect([[
        line30                        |
        rows: 10, cols: 30            |
        rows: 8, cols: 30             |
        rows: 5, cols: 30             |
        ^                              |
        {5:-- TERMINAL --}                |
      ]])
      -- Upstream keeps all the lines, since its limit is approximate. Nero keeps the lines that a
      -- terminal that stays 10 rows tall keeps: the resize to 5 rows deletes no line, so history
      -- still starts at `line16` (#977).
      eq(19, api.nvim_buf_line_count(0))
      try_resize(screen._width, screen._height + 3)
      screen:expect([[
        line28                        |
        line29                        |
        line30                        |
        rows: 10, cols: 30            |
        rows: 8, cols: 30             |
        rows: 5, cols: 30             |
        rows: 8, cols: 30             |
        ^                              |
        {5:-- TERMINAL --}                |
      ]])
      eq(20, api.nvim_buf_line_count(0))
      feed([[<C-\><C-N>8<C-Y>]])
      screen:expect([[
        line20                        |
        line21                        |
        line22                        |
        line23                        |
        line24                        |
        line25                        |
        line26                        |
        ^line27                        |
                                      |
      ]])
    end)
  end)

  describe('with cursor at last row', function()
    before_each(function()
      feed_lines('line', 1, 4)
      screen:expect([[
        tty ready                     |
        line1                         |
        line2                         |
        line3                         |
        line4                         |
        ^                              |
        {5:-- TERMINAL --}                |
      ]])
      fn.setpos("'m", { 0, 3, 4, 0 })
      local ns = api.nvim_create_namespace('test')
      api.nvim_buf_set_extmark(0, ns, 2, 0, { end_col = 5, hl_group = 'ErrorMsg' })
      screen:expect([[
        tty ready                     |
        line1                         |
        {101:line2}                         |
        line3                         |
        line4                         |
        ^                              |
        {5:-- TERMINAL --}                |
      ]])
    end)

    it("outputting more than 'scrollback' lines in Normal mode", function()
      feed([[<C-\><C-N>]])
      feed_lines('new_line', 1, 11)
      screen:expect([[
        new_line7                     |
        new_line8                     |
        new_line9                     |
        new_line10                    |
        new_line11                    |
        ^                              |
                                      |
      ]])
      feed('gg')
      screen:expect([[
        ^line1                         |
        {101:line2}                         |
        line3                         |
        line4                         |
        new_line1                     |
        new_line2                     |
                                      |
      ]])
      eq({ 0, 2, 4, 0 }, fn.getpos("'m"))
      feed('G')
      feed_lines('new_line', 12, 31)
      screen:expect([[
        new_line27                    |
        new_line28                    |
        new_line29                    |
        new_line30                    |
        new_line31                    |
        ^                              |
                                      |
      ]])
      feed('gg')
      screen:expect([[
        ^new_line17                    |
        new_line18                    |
        new_line19                    |
        new_line20                    |
        new_line21                    |
        new_line22                    |
                                      |
      ]])
      eq({ 0, 0, 0, 0 }, fn.getpos("'m"))
    end)

    it('clearing scrollback with ED 3', function()
      -- Clearing empty scrollback and then outputting a line
      feed_data('\027[3J' .. 'line5\n')
      screen:expect([[
        line1                         |
        {101:line2}                         |
        line3                         |
        line4                         |
        line5                         |
        ^                              |
        {5:-- TERMINAL --}                |
      ]])
      eq(7, api.nvim_buf_line_count(0))
      eq({ 0, 3, 4, 0 }, fn.getpos("'m"))
      -- Clearing 1 line of scrollback
      feed_data('\027[3J')
      screen:expect_unchanged(hide_curbuf)
      -- Wait for the terminal refresh, which does not change the screen.
      retry(nil, nil, function()
        eq(6, api.nvim_buf_line_count(0))
      end)
      eq({ 0, 2, 4, 0 }, fn.getpos("'m"))
      -- Outputting a line
      feed_data('line6\n')
      screen:expect([[
        {101:line2}                         |
        line3                         |
        line4                         |
        line5                         |
        line6                         |
        ^                              |
        {5:-- TERMINAL --}                |
      ]])
      eq(7, api.nvim_buf_line_count(0))
      eq({ 0, 2, 4, 0 }, fn.getpos("'m"))
      -- Clearing 1 line of scrollback and then outputting a line
      feed_data('\027[3J' .. 'line7\n')
      screen:expect([[
        line3                         |
        line4                         |
        line5                         |
        line6                         |
        line7                         |
        ^                              |
        {5:-- TERMINAL --}                |
      ]])
      eq(7, api.nvim_buf_line_count(0))
      eq({ 0, 1, 4, 0 }, fn.getpos("'m"))
      -- Check first line of buffer in Normal mode
      feed([[<C-\><C-N>gg]])
      screen:expect([[
        {101:^line2}                         |
        line3                         |
        line4                         |
        line5                         |
        line6                         |
        line7                         |
                                      |
      ]])
      feed('G')
      -- Outputting lines and then clearing scrollback
      skip(is_os('win'), 'FIXME: wrong behavior on Windows, ConPTY bug?')
      feed_data('line8\nline9\n' .. '\027[3J')
      screen:expect([[
        line5                         |
        line6                         |
        line7                         |
        line8                         |
        line9                         |
        ^                              |
                                      |
      ]])
      eq(6, api.nvim_buf_line_count(0))
      eq({ 0, 0, 0, 0 }, fn.getpos("'m"))
    end)

    describe('and 1 line is printed', function()
      before_each(function()
        feed_lines('line', 5, 5)
      end)

      it('will hide the top line', function()
        screen:expect([[
          line1                         |
          {101:line2}                         |
          line3                         |
          line4                         |
          line5                         |
          ^                              |
          {5:-- TERMINAL --}                |
        ]])
        eq(7, api.nvim_buf_line_count(0))
        eq({ 0, 3, 4, 0 }, fn.getpos("'m"))
      end)

      describe('and then 3 more lines are printed', function()
        before_each(function()
          feed_lines('line', 6, 8)
        end)

        it('will hide the top 4 lines', function()
          screen:expect([[
            line4                         |
            line5                         |
            line6                         |
            line7                         |
            line8                         |
            ^                              |
            {5:-- TERMINAL --}                |
          ]])
          eq({ 0, 3, 4, 0 }, fn.getpos("'m"))

          feed('<c-\\><c-n>6k')
          screen:expect([[
            ^line3                         |
            line4                         |
            line5                         |
            line6                         |
            line7                         |
            line8                         |
                                          |
          ]])

          feed('gg')
          screen:expect([[
            ^tty ready                     |
            line1                         |
            {101:line2}                         |
            line3                         |
            line4                         |
            line5                         |
                                          |
          ]])

          feed('G')
          screen:expect([[
            line4                         |
            line5                         |
            line6                         |
            line7                         |
            line8                         |
            ^                              |
                                          |
          ]])
        end)
      end)
    end)

    describe('and height decreased by 1', function()
      local function will_hide_top_line()
        feed([[<C-\><C-N>]])
        try_resize(screen._width - 2, screen._height - 1)
        screen:expect([[
          {101:line2}                       |
          line3                       |
          line4                       |
          rows: 5, cols: 28           |
          ^                            |
                                      |
        ]])
        eq({ 0, 3, 4, 0 }, fn.getpos("'m"))
      end

      it('will hide top line', will_hide_top_line)

      describe('and then decreased by 2', function()
        before_each(function()
          will_hide_top_line()
          try_resize(screen._width - 2, screen._height - 2)
        end)

        it('will hide the top 3 lines', function()
          screen:expect([[
            rows: 5, cols: 28         |
            rows: 3, cols: 26         |
            ^                          |
                                      |
          ]])
          eq(8, api.nvim_buf_line_count(0))
          eq({ 0, 3, 4, 0 }, fn.getpos("'m"))
          feed('3k')
          screen:expect([[
            ^line4                     |
            rows: 5, cols: 28         |
            rows: 3, cols: 26         |
                                      |
          ]])
          feed('gg')
          screen:expect([[
            ^tty ready                 |
            line1                     |
            {101:line2}                     |
                                      |
          ]])
        end)
      end)
    end)
  end)

  describe('with empty lines after the cursor', function()
    -- XXX: Can't test this reliably on Windows unless the cursor is _moved_
    --      by the resize. http://docs.libuv.org/en/v1.x/signal.html
    --      See also: https://github.com/rprichard/winpty/issues/110
    if skip(is_os('win')) then
      return
    end

    describe('and the height is decreased by 2', function()
      before_each(function()
        try_resize(screen._width, screen._height - 2)
      end)

      local function will_delete_last_two_lines()
        screen:expect([[
          tty ready                     |
          rows: 4, cols: 30             |
          ^                              |
                                        |
          {5:-- TERMINAL --}                |
        ]])
        eq(4, api.nvim_buf_line_count(0))
      end

      it('will delete the last two empty lines', will_delete_last_two_lines)

      describe('and then decreased by 1', function()
        before_each(function()
          will_delete_last_two_lines()
          try_resize(screen._width, screen._height - 1)
        end)

        it('will delete the last line and hide the first', function()
          screen:expect([[
            rows: 4, cols: 30             |
            rows: 3, cols: 30             |
            ^                              |
            {5:-- TERMINAL --}                |
          ]])
          eq(4, api.nvim_buf_line_count(0))
          feed('<c-\\><c-n>gg')
          screen:expect([[
            ^tty ready                     |
            rows: 4, cols: 30             |
            rows: 3, cols: 30             |
                                          |
          ]])
          feed('a')
          screen:expect([[
            rows: 4, cols: 30             |
            rows: 3, cols: 30             |
            ^                              |
            {5:-- TERMINAL --}                |
          ]])
        end)
      end)
    end)
  end)

  describe('with 4 lines hidden in the scrollback', function()
    before_each(function()
      feed_lines('line', 1, 4)
      screen:expect([[
        tty ready                     |
        line1                         |
        line2                         |
        line3                         |
        line4                         |
        ^                              |
        {5:-- TERMINAL --}                |
      ]])
      fn.setpos("'m", { 0, 3, 4, 0 })
      local ns = api.nvim_create_namespace('test')
      api.nvim_buf_set_extmark(0, ns, 2, 0, { end_col = 5, hl_group = 'ErrorMsg' })
      screen:expect([[
        tty ready                     |
        line1                         |
        {101:line2}                         |
        line3                         |
        line4                         |
        ^                              |
        {5:-- TERMINAL --}                |
      ]])
      try_resize(screen._width, screen._height - 3)
      screen:expect([[
        line4                         |
        rows: 3, cols: 30             |
        ^                              |
        {5:-- TERMINAL --}                |
      ]])
      eq(7, api.nvim_buf_line_count(0))
    end)

    describe('and the height is increased by 1', function()
      -- XXX: Can't test this reliably on Windows unless the cursor is _moved_
      --      by the resize. http://docs.libuv.org/en/v1.x/signal.html
      --      See also: https://github.com/rprichard/winpty/issues/110
      if skip(is_os('win')) then
        return
      end
      local function pop_then_push()
        try_resize(screen._width, screen._height + 1)
        screen:expect([[
          line4                         |
          rows: 3, cols: 30             |
          rows: 4, cols: 30             |
          ^                              |
          {5:-- TERMINAL --}                |
        ]])
        eq({ 0, 3, 4, 0 }, fn.getpos("'m"))
      end

      it('will pop 1 line and then push it back', pop_then_push)

      describe('and then by 3', function()
        before_each(function()
          pop_then_push()
          eq(8, api.nvim_buf_line_count(0))
          try_resize(screen._width, screen._height + 3)
        end)

        local function pop3_then_push1()
          screen:expect([[
            {101:line2}                         |
            line3                         |
            line4                         |
            rows: 3, cols: 30             |
            rows: 4, cols: 30             |
            rows: 7, cols: 30             |
            ^                              |
            {5:-- TERMINAL --}                |
          ]])
          eq(9, api.nvim_buf_line_count(0))
          eq({ 0, 3, 4, 0 }, fn.getpos("'m"))
          feed('<c-\\><c-n>gg')
          screen:expect([[
            ^tty ready                     |
            line1                         |
            {101:line2}                         |
            line3                         |
            line4                         |
            rows: 3, cols: 30             |
            rows: 4, cols: 30             |
                                          |
          ]])
        end

        it('will pop 3 lines and then push one back', pop3_then_push1)

        describe('and then by 4', function()
          before_each(function()
            pop3_then_push1()
            feed('Gi')
            try_resize(screen._width, screen._height + 4)
          end)

          it('will show all lines and leave a blank one at the end', function()
            screen:expect([[
              tty ready                     |
              line1                         |
              {101:line2}                         |
              line3                         |
              line4                         |
              rows: 3, cols: 30             |
              rows: 4, cols: 30             |
              rows: 7, cols: 30             |
              rows: 11, cols: 30            |
              ^                              |
                                            |
              {5:-- TERMINAL --}                |
            ]])
            -- since there's an empty line after the cursor, the buffer line
            -- count equals the terminal screen height
            eq(11, api.nvim_buf_line_count(0))
            eq({ 0, 3, 4, 0 }, fn.getpos("'m"))
          end)
        end)
      end)
    end)
  end)

  it('reducing &scrollback deletes extra lines immediately', function()
    feed_lines('line', 1, 30)
    screen:expect([[
      line26                        |
      line27                        |
      line28                        |
      line29                        |
      line30                        |
      ^                              |
      {5:-- TERMINAL --}                |
    ]])
    local term_height = 6 -- Actual terminal screen height, not the scrollback
    -- Initial
    local scrollback = api.nvim_get_option_value('scrollback', { buf = buf })
    eq(scrollback + term_height, fn.line('$'))
    eq(scrollback + term_height, fn.line('.'))
    n.fn.setpos("'m", { 0, scrollback + 1, 4, 0 })
    local ns = api.nvim_create_namespace('test')
    api.nvim_buf_set_extmark(0, ns, scrollback, 0, { end_col = 6, hl_group = 'ErrorMsg' })
    screen:expect([[
      {101:line26}                        |
      line27                        |
      line28                        |
      line29                        |
      line30                        |
      ^                              |
      {5:-- TERMINAL --}                |
    ]])
    -- Reduction
    scrollback = scrollback - 2
    may_hide_curbuf()
    api.nvim_set_option_value('scrollback', scrollback, { buf = buf })
    may_restore_curbuf()
    eq(scrollback + term_height, fn.line('$'))
    eq(scrollback + term_height, fn.line('.'))
    screen:expect_unchanged(hide_curbuf)
    eq({ 0, scrollback + 1, 4, 0 }, n.fn.getpos("'m"))
  end)
end

describe(':terminal scrollback', function()
  describe('in current buffer', function()
    test_terminal_scrollback(false)
  end)

  describe('in hidden buffer', function()
    test_terminal_scrollback(true)
  end)
end)

describe(':terminal full reset (RIS) #556', function()
  local screen --- @type test.functional.ui.screen

  before_each(function()
    clear()
    screen = tt.setup_screen(nil, nil, 30)
    local data = ''
    for i = 1, 30 do
      data = data .. 'line' .. i .. '\n'
    end
    feed_data(data)
    screen:expect([[
      line26                        |
      line27                        |
      line28                        |
      line29                        |
      line30                        |
      ^                              |
      {5:-- TERMINAL --}                |
    ]])
  end)

  it('deletes the history and the marks of every line', function()
    feed([[<C-\><C-N>M$]])
    local row = fn.line('.')
    fn.setpos("'h", { 0, 2, 2, 0 })
    fn.setpos("'m", { 0, row, 4, 0 })
    local ns = api.nvim_create_namespace('test')
    api.nvim_buf_set_extmark(0, ns, row - 1, 0, { end_col = 6, hl_group = 'ErrorMsg' })
    local line_count = api.nvim_buf_line_count(0)
    -- DECSTR (`tput init`) keeps them.
    feed_data('\027[!pkept')
    screen:expect([[
      line26                        |
      line27                        |
      {101:line2^8}                        |
      line29                        |
      line30                        |
      kept                          |
                                    |
    ]])
    eq(line_count, api.nvim_buf_line_count(0))
    eq({ 0, 2, 2, 0 }, fn.getpos("'h"))
    eq({ 0, row, 4, 0 }, fn.getpos("'m"))
    feed_data('\027c')
    screen:expect([[
      ^                              |
                                    |*6
    ]])
    eq(6, api.nvim_buf_line_count(0))
    eq({ 0, 0, 0, 0 }, fn.getpos("'h"))
    eq({ 0, 0, 0, 0 }, fn.getpos("'m"))
    eq({ { 1, 0, 0 } }, api.nvim_buf_get_extmarks(0, ns, 0, -1, {}))
    feed_data('after')
    screen:expect([[
      ^after                         |
                                    |*6
    ]])
  end)

  it('deletes the marks of the last line too', function()
    -- Upstream keeps the last line, so its marks and extmarks move to line 1 (see MAINTAIN.md).
    feed_data('abcdef')
    screen:expect([[
      line26                        |
      line27                        |
      line28                        |
      line29                        |
      line30                        |
      abcdef^                        |
      {5:-- TERMINAL --}                |
    ]])
    feed([[<C-\><C-N>]])
    local last = api.nvim_buf_line_count(0)
    fn.setpos("'z", { 0, last, 3, 0 })
    local ns = api.nvim_create_namespace('test')
    api.nvim_buf_set_extmark(0, ns, last - 1, 2, { end_col = 4, hl_group = 'ErrorMsg' })
    feed_data('\027cafter')
    screen:expect([[
      after                         |
                                    |*4
      ^                              |
                                    |
    ]])
    eq({ 0, 0, 0, 0 }, fn.getpos("'z"))
    eq({ { 1, 0, 0 } }, api.nvim_buf_get_extmarks(0, ns, 0, -1, {}))
  end)

  it('deletes the history from the alternate screen', function()
    feed_data('\027[?1049h\027[Halt')
    screen:expect([[
      alt^                           |
                                    |*5
      {5:-- TERMINAL --}                |
    ]])
    feed_data('\027cafter')
    screen:expect([[
      after^                         |
                                    |*5
      {5:-- TERMINAL --}                |
    ]])
    eq({ 'after', '', '', '', '', '' }, api.nvim_buf_get_lines(0, 0, -1, true))
  end)
end)

describe(':terminal prints more lines than the screen height and exits', function()
  it('will push extra lines to scrollback', function()
    clear()
    local screen = Screen.new(30, 7, { rgb = false })
    screen:add_extra_attr_ids({ [100] = { foreground = 12 } })
    command(
      ("call jobstart(['%s', '10'], {'term':v:true}) | startinsert"):format(testprg('tty-test'))
    )
    screen:expect([[
      line5                         |
      line6                         |
      line7                         |
      line8                         |
      line9                         |
      ^[Process exited 0]            |
      {5:-- TERMINAL --}                |
    ]])
    feed('<cr>')
    -- closes the buffer correctly after pressing a key
    screen:expect([[
      ^                              |
      {100:~                             }|*5
                                    |
    ]])
  end)
end)

-- A scroll that moves every row of a region at the top of the screen, at full width, moves the
-- rows into history, as a scroll of fewer rows does and as libghostty-vt's `index` and `scrollUp`
-- do (#745).
describe(':terminal scroll of every row of a region at the top', function()
  it('moves the rows into history #745', function()
    for _, case in ipairs({
      -- A line feed on a terminal one row high.
      { 1, 'a\r\nb\r\nc', { 'a', 'b', 'Z' } },
      -- SU by the region's height or more moves as many rows as the region has.
      { 2, 'a\r\nb\027[2S', { 'a', 'b', 'Z', '' } },
      { 3, 'a\r\nb\r\nc\027[9S', { 'a', 'b', 'c', 'Z', '', '' } },
      { 3, 'a\r\nb\r\nc\027[1;2r\027[2S', { 'a', 'b', 'Z', '', 'c' } },
      -- No rows go into history from a region below the top, between left and right margins, or
      -- on the alternate screen, or for SD.
      { 3, 'a\r\nb\r\nc\027[2;3r\027[2S', { 'Z', '', '' } },
      { 2, 'a\r\nb\027[?69h\027[1;40s\027[2S', { 'Z', '' } },
      { 2, 'a\r\nb\027[?69h\027[3;80s\027[2S', { 'Z', 'b' } },
      { 3, 'a\r\nb\r\nc\027[3T', { 'Z', '', '' } },
      { 1, '\027[?1049ha\r\nb\027[?1049l', { 'Z' } },
    }) do
      clear()
      command('resize ' .. case[1])
      local term = api.nvim_open_term(0, {})
      -- The last character shows that the terminal has processed the input.
      api.nvim_chan_send(term, case[2] .. '\027[HZ')
      retry(nil, nil, function()
        eq(case[3], api.nvim_buf_get_lines(0, 0, -1, false), vim.inspect(case[2]))
      end)
    end
  end)
end)

-- CSI 22 J, a kitty extension, moves the rows down to the last one that isn't empty into history,
-- as libghostty-vt's `Screen.scrollClear` does, whatever the scroll region and margins are (#688).
describe(':terminal CSI 22 J', function()
  local function lines()
    local ls = api.nvim_buf_get_lines(0, 0, -1, false)
    for i, l in ipairs(ls) do
      ls[i] = l:gsub('%s+$', '')
    end
    return ls
  end

  it('moves the screen into history #688', function()
    local base = 'out1\r\nout2\r\np$'
    local moved = { 'out1', 'out2', 'p$', 'Z', '', '', '', '', '' }
    local x80, a100 = ('x'):rep(80), ('a'):rep(100)
    local wide = '\239\188\144' -- U+FF10, 2 columns wide
    for _, case in ipairs({
      { base .. '\027[22JZ', moved },
      { base .. '\027[H\027[22JZ', moved },
      { base .. '\027[?22JZ', moved },
      -- An empty last parameter is dropped.
      { base .. '\027[22;JZ', moved },
      -- The cursor goes up with its row, or to the top-left corner when its row went into
      -- history, even in origin mode. Margins don't limit the scroll.
      { base .. '\027[2;4r\027[?6h\027[22JZ', moved },
      {
        base .. '\027[2;4r\027[?6h\027[3;2H\027[22JZ',
        { 'out1', 'out2', 'p$', ' Z', '', '', '', '', '' },
      },
      {
        base .. '\027[2;4r\027[6;3H\027[22JZ',
        { 'out1', 'out2', 'p$', '', '', '  Z', '', '', '' },
      },
      {
        base .. '\027[?69h\027[5;20s\027[6;3H\027[22JZ',
        { 'out1', 'out2', 'p$', '', '', '  Z', '', '', '' },
      },
      { 'out1\r\nout2\r\n\027[5;4H\027[22JZ', { 'out1', 'out2', '', '', '   Z', '', '', '' } },
      { '\027[4;5H\027[22JZ', { '', '', '', '    Z', '', '' } },
      { '\027[22JZ', { 'Z', '', '', '', '', '' } },
      -- It ends a pending wrap. A line that the program printed is one line, which keeps all its rows
      -- in history (#971).
      { x80 .. '\027[22JZ', { x80, 'Z', '', '', '', '', '' } },
      { a100 .. '\027[22JZ', { a100, 'Z', '', '', '', '', '' } },
      { a100 .. '\r\n\r\n\027[22JZ', { a100, '', 'Z', '', '', '', '' } },
      { '\027#6abc\r\n\027[22JZ', { 'abc', 'Z', '', '', '', '', '' } },
      -- A row of spaces or with a background color isn't empty; one erased with only an underline
      -- or a text color is.
      { 'out1\r\n   \r\n\027[22JZ', { 'out1', '', 'Z', '', '', '', '', '' } },
      { 'out1\r\n\027[41m\027[K\027[m\r\n\027[22JZ', { 'out1', '', 'Z', '', '', '', '', '' } },
      { 'out1\r\n\027[41m\027[3X\027[m\r\n\027[22JZ', { 'out1', '', 'Z', '', '', '', '', '' } },
      { 'out1\r\n\027[4;31m\027[K\027[m\r\n\027[22JZ', { 'out1', '', 'Z', '', '', '', '' } },
      -- A row with only the column that a wide character skipped when it wrapped is empty once the
      -- character is gone, after EL as after ECH; libghostty-vt moves it after EL (#975). The row
      -- below still continues its line, which keeps the column as a blank, so `Z` stays where the
      -- program put it (#971). While the character is there, the row below it isn't empty.
      { '\027[2;80H' .. wide .. '\027[2K\027[22JZ', { '', (' '):rep(82) .. 'Z', '', '', '' } },
      {
        '\027[2;80H' .. wide .. '\027[3;1H\027[2X\027[3;3H\027[22JZ',
        { '', (' '):rep(82) .. 'Z', '', '', '' },
      },
      {
        '\027[2;80H' .. wide .. '\027[22JZ',
        { '', (' '):rep(79) .. wide, 'Z', '', '', '', '', '' },
      },
      { '\027[2;80H' .. wide .. '\027[3;6r\027[S\027[r\027[22JZ', { 'Z', '', '', '', '', '' } },
      -- Parameters after the first are ignored, and a colon makes the sequence ignored (#749).
      { base .. '\027[22;1JZ', moved },
      { base .. '\027[22;;JZ', moved },
      { base .. '\027[22:JZ', { 'out1', 'out2', 'p$Z', '', '', '' } },
    }) do
      clear()
      command('resize 6')
      local term = api.nvim_open_term(0, {})
      api.nvim_chan_send(term, case[1])
      retry(nil, nil, function()
        eq(case[2], lines(), vim.inspect(case[1]))
      end)
    end
  end)

  -- In origin mode, the cursor stays above the scroll region, where CSI 22 J put it, until a
  -- sequence moves it, as in libghostty-vt: no sequence moves it into the margins unless it
  -- defines that (#748).
  it('leaves the cursor above the scroll region in origin mode #748', function()
    local base = 'out1\r\nout2\r\np$\027[2;4r\027[?6h\027[22J'
    --- The lines with `text` on screen row `row`.
    local function at(row, text)
      local ls = { 'out1', 'out2', 'p$', '', '', '', '', '', '' }
      ls[3 + row] = text
      return ls
    end
    for _, case in ipairs({
      { 'Z', at(1, 'Z') },
      { '\027[KZ', at(1, 'Z') },
      { '\027[mZ', at(1, 'Z') },
      { '\027[AZ', at(1, 'Z') },
      { '\027[3CZ', at(1, '   Z') },
      { '\027[BZ', at(2, 'Z') },
      { '\027[1;1HZ', at(2, 'Z') },
      { '\nZ', at(2, 'Z') },
      { '\027[9BZ', at(4, 'Z') },
      { '\027MZ', at(1, 'Z') },
    }) do
      clear()
      command('resize 6')
      local term = api.nvim_open_term(0, {})
      api.nvim_chan_send(term, base .. case[1])
      retry(nil, nil, function()
        eq(case[2], lines(), vim.inspect(case[1]))
      end)
    end
  end)

  it('discards the rows of the alternate screen #688', function()
    for _, case in ipairs({
      { '', { '', '', '', '', '', '' } },
      { 'pri\r\n', { 'pri', '', '', '', '', '' } },
    }) do
      clear()
      command('resize 6')
      local term = api.nvim_open_term(0, {})
      api.nvim_chan_send(term, case[1] .. '\027[?1049halt1\r\nalt2\r\n\027[22JZ')
      retry(nil, nil, function()
        eq({ 'Z', '', '', '', '', '' }, lines())
      end)
      api.nvim_chan_send(term, '\027[?1049l')
      retry(nil, nil, function()
        eq(case[2], lines())
      end)
    end
  end)

  it('gives the rows it adds the default colors #688', function()
    clear()
    local screen = Screen.new(20, 6)
    local term = api.nvim_open_term(0, {})
    api.nvim_chan_send(term, '\027[41mab\r\ncd\027[22J\027[mZ')
    retry(nil, nil, function()
      eq({ 'ab', 'cd', 'Z', '', '', '', '' }, lines())
    end)
    command('normal! G')
    screen:expect([[
      Z                   |
                          |*3
      ^                    |
                          |
    ]])
  end)

  it('ends a pending wrap on a terminal one column wide #688', function()
    clear()
    command('vnew')
    command('vertical resize 1')
    command('resize 6')
    local term = api.nvim_open_term(0, {})
    api.nvim_chan_send(term, 'a\027[22JZ')
    retry(nil, nil, function()
      eq({ 'a', 'Z', '', '', '', '', '' }, lines())
    end)
  end)

  -- A line feed at the bottom of a region ends the wraps between rows that it separates, so the
  -- column that a wide character skipped at the end of such a row is an ordinary blank, and a row
  -- holding only it is empty: the row above the region, and the region's bottom row, which moves
  -- up. libghostty-vt keeps both wraps and moves the row into history (#683).
  it('keeps a row that holds only a skipped column after its wrap ended #683', function()
    local wide = '\239\188\144' -- U+FF10, 2 columns wide
    for _, seq in ipairs({
      '\027[2;80H' .. wide .. '\027[3;6r\027[6H\n\027[r\027[22JZ',
      '\027[3;80H' .. wide .. '\027[2K\027[2;3r\027[3H\n\027[r\027[22JZ',
    }) do
      clear()
      command('resize 6')
      local term = api.nvim_open_term(0, {})
      api.nvim_chan_send(term, seq)
      retry(nil, nil, function()
        eq({ 'Z', '', '', '', '', '' }, lines(), vim.inspect(seq))
      end)
    end
  end)
end)

--- Opens a terminal in the current window whose input `wait_term_size()` reads.
--- @return integer chan
local function open_term_with_input()
  return exec_lua(function()
    _G.input_data = _G.input_data or {}
    return vim.api.nvim_open_term(0, {
      on_input = function(_, chan, _, data)
        _G.input_data[chan] = (_G.input_data[chan] or '') .. data
      end,
    })
  end)
end

--- Waits until the terminal of `chan` is `rows` by `cols`: a resize waits for the next refresh. Mode
--- 2048 reports the size when it is set.
local function wait_term_size(chan, rows, cols)
  retry(nil, nil, function()
    exec_lua(function(c)
      _G.input_data[c] = ''
    end, chan)
    api.nvim_chan_send(chan, '\027[?2048h\027[?2048l')
    poke_eventloop()
    eq(
      ('\027[48;%d;%d;0;0t'):format(rows, cols),
      exec_lua(function(c)
        return _G.input_data[c]
      end, chan)
    )
  end)
end

describe("'scrollback' option", function()
  before_each(function()
    clear()
  end)

  local function set_fake_shell()
    api.nvim_set_option_value('shell', string.format('"%s" INTERACT', testprg('shell-test')), {})
  end

  it('set to 0 behaves as the maximum in a terminal buffer', function()
    local screen
    if is_os('win') then
      command([[let $PROMPT='$$']])
      screen = tt.setup_screen(nil, { 'cmd.exe' }, 30)
    else
      command('let $PS1 = "$"')
      screen = tt.setup_screen(nil, { 'sh' }, 30)
    end

    api.nvim_set_option_value('scrollback', 0, {})
    eq(1000000, api.nvim_get_option_value('scrollback', {}))
    -- Wait for the prompt: a command sent before it is echoed first, and its output then
    -- follows the prompt on the same line.
    screen:expect { any = '%$' }
    feed_data(('%s REP 31 line%s'):format(testprg('shell-test'), is_os('win') and '\r' or '\n'))
    screen:expect { any = '30: line                      ' }
    retry(nil, nil, function()
      neq(0, fn.search([[^0: line]], 'nw'))
    end)
  end)

  it('deletes lines (only) if necessary', function()
    local screen
    if is_os('win') then
      command([[let $PROMPT='$$']])
      screen = tt.setup_screen(nil, { 'cmd.exe' }, 30)
    else
      command('let $PS1 = "$"')
      screen = tt.setup_screen(nil, { 'sh' }, 30)
    end

    api.nvim_set_option_value('scrollback', 200, {})

    -- Wait for prompt.
    screen:expect { any = '%$' }

    feed_data(('%s REP 31 line%s'):format(testprg('shell-test'), is_os('win') and '\r' or '\n'))
    if is_os('win') then
      -- Wait for the prompt. The empty line before it scrolls one more line
      -- into the scrollback, which deletes line 1 if 'scrollback' is 10.
      screen:expect([[
        27: line                      |
        28: line                      |
        29: line                      |
        30: line                      |
                                      |
        $^                             |
        {5:-- TERMINAL --}                |
      ]])
    else
      screen:expect { any = '30: line                      ' }
    end

    retry(nil, nil, function()
      neq(0, fn.search([[^0: line]], 'nw'))
    end)
    api.nvim_set_option_value('scrollback', 10, {})
    poke_eventloop()
    retry(nil, nil, function()
      eq(16, fn.line('$')) -- 10 lines of scrollback and 6 rows
    end)
    local first_line = fn.getline(1)
    api.nvim_set_option_value('scrollback', 10000, {})
    retry(nil, nil, function()
      eq(16, fn.line('$'))
    end)
    -- Terminal job data is received asynchronously, may happen before the
    -- 'scrollback' option is synchronized with the internal sb_buffer.
    command('sleep 100m')

    feed_data(('%s REP 41 line%s'):format(testprg('shell-test'), is_os('win') and '\r' or '\n'))
    if is_os('win') then
      screen:expect([[
        37: line                      |
        38: line                      |
        39: line                      |
        40: line                      |
                                      |
        $^                             |
        {5:-- TERMINAL --}                |
      ]])
    else
      screen:expect([[
        36: line                      |
        37: line                      |
        38: line                      |
        39: line                      |
        40: line                      |
        {MATCH:.*}|
        {5:-- TERMINAL --}                |
      ]])
    end
    -- The larger limit kept every line.
    eq(first_line, fn.getline(1))
    eq(true, fn.line('$') >= 16 + 41)

    -- Verify off-screen state
    eq((is_os('win') and '36: line' or '35: line'), eval("getline(line('w0') - 1)->trim(' ', 2)"))
    eq((is_os('win') and '27: line' or '26: line'), eval("getline(line('w0') - 10)->trim(' ', 2)"))
  end)

  --- Opens a terminal in the current buffer with 'scrollback' set to 10.
  --- @return integer buf
  --- @return integer chan
  local function open_full_terminal()
    Screen.new(80, 24)
    local buf = api.nvim_get_current_buf()
    local chan = api.nvim_open_term(buf, {})
    api.nvim_set_option_value('scrollback', 10, { buf = buf })
    return buf, chan
  end

  --- Sends 500 lines in one call, then waits until the buffer shows the last one.
  local function send_lines(buf, chan, prefix)
    local lines = {}
    for i = 1, 500 do
      lines[i] = prefix .. i
    end
    api.nvim_chan_send(chan, table.concat(lines, '\r\n') .. '\r\n')
    retry(nil, 3000, function()
      eq({ prefix .. '500', '' }, api.nvim_buf_get_lines(buf, -3, -1, true))
    end)
  end

  it('increasing applies to output before the next refresh #521', function()
    local buf, chan = open_full_terminal()
    send_lines(buf, chan, 'old')
    local first_line = api.nvim_buf_get_lines(buf, 0, 1, true)
    local line_count = api.nvim_buf_line_count(buf)

    api.nvim_set_option_value('scrollback', 2000, { buf = buf })
    send_lines(buf, chan, 'new')
    eq(line_count + 500, api.nvim_buf_line_count(buf))
    eq(first_line, api.nvim_buf_get_lines(buf, 0, 1, true))
  end)

  -- Upstream keeps every line here, since its limit is approximate. Nero keeps 'scrollback' lines
  -- exactly, and the resize keeps them all (#977).
  it('DWIM in a narrow window', function()
    Screen.new(80, 24)
    local buf = api.nvim_get_current_buf()
    local chan = open_term_with_input()
    api.nvim_set_option_value('scrollback', 2000, { buf = buf })
    local lines = {}
    for i = 1, 2500 do
      lines[i] = ('line%05d'):format(i):rep(9):sub(1, 80)
    end
    api.nvim_chan_send(chan, ('%s\r\n'):format(table.concat(lines, '\r\n')))
    retry(nil, 3000, function()
      eq({ lines[2500], '' }, api.nvim_buf_get_lines(buf, -3, -1, true))
    end)
    local kept = api.nvim_buf_get_lines(buf, 0, -1, true)
    eq(2000 + api.nvim_win_get_height(0), #kept)

    -- Reflowed at 78 columns, each line takes 2 rows, and the screen shows half the lines.
    command('vnew | wincmd p | vertical resize 78')
    wait_term_size(chan, api.nvim_win_get_height(0), 78)
    eq(kept, api.nvim_buf_get_lines(buf, 0, -1, true))
    command('only')
    wait_term_size(chan, api.nvim_win_get_height(0), 80)
    eq(kept, api.nvim_buf_get_lines(buf, 0, -1, true))
  end)

  it(':setglobal does not increase the current terminal limit', function()
    local buf, chan = open_full_terminal()
    send_lines(buf, chan, 'old')
    local line_count = api.nvim_buf_line_count(buf)

    command('setglobal scrollback=2000')
    eq(10, api.nvim_get_option_value('scrollback', { buf = buf }))
    send_lines(buf, chan, 'new')
    eq(line_count, api.nvim_buf_line_count(buf))
  end)

  it('defaults to 10000 in :terminal buffers', function()
    set_fake_shell()
    command('terminal')
    eq(10000, api.nvim_get_option_value('scrollback', {}))
  end)

  it('error if set to invalid value', function()
    eq('Vim(set):E474: Invalid argument: scrollback=-2', pcall_err(command, 'set scrollback=-2'))
    eq(
      'Vim(set):E474: Invalid argument: scrollback=1000001',
      pcall_err(command, 'set scrollback=1000001')
    )
  end)

  it('defaults to -1 on normal buffers', function()
    command('new')
    eq(-1, api.nvim_get_option_value('scrollback', {}))
  end)

  it(':setlocal in a :terminal buffer', function()
    set_fake_shell()

    -- _Global_ scrollback=-1 defaults :terminal to 10_000.
    command('setglobal scrollback=-1')
    command('terminal')
    eq(10000, api.nvim_get_option_value('scrollback', {}))

    -- _Local_ scrollback=-1 in :terminal forces the _maximum_.
    command('setlocal scrollback=-1')
    retry(nil, nil, function() -- Fixup happens on refresh, not immediately.
      eq(1000000, api.nvim_get_option_value('scrollback', {}))
    end)

    -- _Local_ scrollback=-1 during TermOpen forces the maximum. #9605
    command('setglobal scrollback=-1')
    command('autocmd TermOpen * setlocal scrollback=-1')
    command('terminal')
    eq(1000000, api.nvim_get_option_value('scrollback', {}))
  end)

  it(':setlocal in a normal buffer', function()
    command('new')
    -- :setlocal to -1.
    command('setlocal scrollback=-1')
    eq(-1, api.nvim_get_option_value('scrollback', {}))
    -- :setlocal to anything except -1. Currently, this just has no effect.
    command('setlocal scrollback=42')
    eq(42, api.nvim_get_option_value('scrollback', {}))
  end)

  it(':set updates local value and global default', function()
    set_fake_shell()
    command('set scrollback=42') -- set global value
    eq(42, api.nvim_get_option_value('scrollback', {}))
    command('terminal')
    eq(42, api.nvim_get_option_value('scrollback', {})) -- inherits global default
    command('setlocal scrollback=99')
    eq(99, api.nvim_get_option_value('scrollback', {}))
    command('set scrollback<') -- reset to global default
    eq(42, api.nvim_get_option_value('scrollback', {}))
    command('setglobal scrollback=734') -- new global default
    eq(42, api.nvim_get_option_value('scrollback', {})) -- local value did not change
    command('terminal')
    eq(734, api.nvim_get_option_value('scrollback', {}))
  end)
end)

describe(':terminal resize', function()
  before_each(clear)

  -- Two terminals of the same size print the same lines, and only the first is resized. Back at
  -- its size, it has the lines of the other, as if it had never been resized: a resize deletes no
  -- line, and the lines that the screen no longer shows don't count against 'scrollback' while it
  -- is smaller. Clearing history while it is smaller keeps that allowance, since the screen still
  -- shows fewer lines (#977).
  describe('keeps the lines that a terminal that was not resized keeps #977', function()
    local function line(i)
      return ('L%06d'):format(i):rep(12):sub(1, 80)
    end

    for _, case in ipairs({
      {
        'narrower',
        { print = 300 },
        { cmd = 'vnew | wincmd p | vertical resize 78', keeps = true },
        { print = 5 },
        { cmd = 'only' },
        { print = 1 },
      },
      {
        'shorter',
        { print = 300 },
        { cmd = 'new | wincmd p | resize 5', keeps = true },
        { print = 7 },
        { cmd = 'only' },
        { print = 1 },
      },
      {
        'one column wide',
        { print = 300 },
        { cmd = 'vnew | wincmd p | vertical resize 1', keeps = true },
        { print = 3 },
        { cmd = 'only' },
        { print = 1 },
      },
      {
        'narrower with history not full',
        { print = 110 },
        { cmd = 'vnew | wincmd p | vertical resize 78', keeps = true },
        { print = 20 },
        { cmd = 'only' },
        { print = 1 },
      },
      {
        'narrower in two steps, then wider in two steps',
        { print = 300 },
        { cmd = 'vnew | wincmd p | vertical resize 60', keeps = true },
        { print = 5 },
        { cmd = 'vertical resize 50', keeps = true },
        { print = 5 },
        { cmd = 'vertical resize 70' },
        { print = 5 },
        { cmd = 'only' },
        { print = 1 },
      },
      {
        "narrower with 'scrollback' lowered",
        { print = 300 },
        { cmd = 'vnew | wincmd p | vertical resize 78' },
        { scrollback = 50 },
        { print = 5 },
        { cmd = 'only' },
        { print = 1 },
      },
      {
        "narrower with 'scrollback' raised",
        { print = 300 },
        { cmd = 'vnew | wincmd p | vertical resize 78' },
        { scrollback = 1000 },
        { print = 2000 },
        { cmd = 'only' },
        { print = 1 },
      },
      {
        'narrower with history cleared (ED 3)',
        { print = 300 },
        { cmd = 'vnew | wincmd p | vertical resize 78' },
        { send = '\027[3J' },
        { print = 150 },
        { cmd = 'only' },
        { print = 1 },
      },
      {
        'narrower with a full reset (RIS)',
        { print = 300 },
        { cmd = 'vnew | wincmd p | vertical resize 78' },
        { send = '\027c' },
        { print = 150 },
        { cmd = 'only' },
        { print = 1 },
      },
      {
        'narrower with history cleared, then wider before history fills',
        { print = 300 },
        { cmd = 'vnew | wincmd p | vertical resize 78' },
        { send = '\027[3J' },
        { print = 3 },
        { cmd = 'only' },
        { print = 400 },
      },
      {
        'shorter while a full-screen program shows',
        { print = 300 },
        { send = '\027[?1049h\027[Hfull screen' },
        { cmd = 'new | wincmd p | resize 5' },
        { send = '\027[?1049l' },
        { print = 5 },
        { cmd = 'only' },
        { print = 1 },
      },
    }) do
      local name = table.remove(case, 1)
      it(name, function()
        local terms = {}
        for _ = 1, 2 do
          command('tabnew')
          local buf = api.nvim_get_current_buf()
          local chan = open_term_with_input()
          api.nvim_set_option_value('scrollback', 100, { buf = buf })
          table.insert(terms, { buf = buf, chan = chan, tab = api.nvim_get_current_tabpage() })
        end
        local count = 0
        for _, step in ipairs(case) do
          if step.print then
            local lines = {}
            for i = 1, step.print do
              lines[i] = line(count + i)
            end
            count = count + step.print
            for _, term in ipairs(terms) do
              api.nvim_chan_send(term.chan, table.concat(lines, '\r\n') .. '\r\n')
            end
            for _, term in ipairs(terms) do
              retry(nil, nil, function()
                eq({ line(count), '' }, api.nvim_buf_get_lines(term.buf, -3, -1, true))
              end)
            end
          elseif step.send then
            for _, term in ipairs(terms) do
              api.nvim_chan_send(term.chan, step.send)
            end
          elseif step.scrollback then
            for _, term in ipairs(terms) do
              api.nvim_set_option_value('scrollback', step.scrollback, { buf = term.buf })
            end
            poke_eventloop()
          else
            local term = terms[1]
            local before = api.nvim_buf_get_lines(term.buf, 0, -1, true)
            api.nvim_set_current_tabpage(term.tab)
            command(step.cmd)
            wait_term_size(term.chan, api.nvim_win_get_height(0), api.nvim_win_get_width(0))
            if step.keeps then
              eq(before, api.nvim_buf_get_lines(term.buf, 0, -1, true), step.cmd)
            end
          end
        end
        eq(
          api.nvim_buf_get_lines(terms[2].buf, 0, -1, true),
          api.nvim_buf_get_lines(terms[1].buf, 0, -1, true)
        )
      end)
    end

    -- A terminal that was taller keeps the lines that its taller screen showed while it is
    -- shorter, so that it shows them when it is taller again.
    it('shorter after it was taller', function()
      local terms = {}
      for k = 1, 2 do
        command('tabnew')
        if k == 1 then
          command('new | wincmd p | resize 10')
        end
        local buf = api.nvim_get_current_buf()
        local chan = open_term_with_input()
        api.nvim_set_option_value('scrollback', 100, { buf = buf })
        table.insert(terms, { buf = buf, chan = chan, tab = api.nvim_get_current_tabpage() })
      end
      local function print_lines(first, last)
        local lines = {}
        for i = first, last do
          table.insert(lines, line(i))
        end
        for _, term in ipairs(terms) do
          api.nvim_chan_send(term.chan, table.concat(lines, '\r\n') .. '\r\n')
        end
        for _, term in ipairs(terms) do
          retry(nil, nil, function()
            eq({ line(last), '' }, api.nvim_buf_get_lines(term.buf, -3, -1, true))
          end)
        end
      end
      local function resize_first(cmd)
        api.nvim_set_current_tabpage(terms[1].tab)
        command(cmd)
        wait_term_size(terms[1].chan, api.nvim_win_get_height(0), api.nvim_win_get_width(0))
      end
      print_lines(1, 300)
      resize_first('only')
      resize_first('new | wincmd p | resize 10')
      print_lines(301, 600)
      resize_first('only')
      eq(
        api.nvim_buf_get_lines(terms[2].buf, 0, -1, true),
        api.nvim_buf_get_lines(terms[1].buf, 0, -1, true)
      )
    end)

    -- History keeps no more lines beyond 'scrollback' than the terminal has had rows. Here the
    -- lines that resizes moved into history would be more: clearing it keeps their count, and the
    -- taller screen then takes back no line.
    it('keeps no more lines than the terminal has had rows', function()
      local buf = api.nvim_get_current_buf()
      local chan = open_term_with_input()
      api.nvim_set_option_value('scrollback', 100, { buf = buf })
      local rows = api.nvim_win_get_height(0)
      local count = 0
      local function print_lines(n)
        local lines = {}
        for i = 1, n do
          lines[i] = line(count + i)
        end
        count = count + n
        api.nvim_chan_send(chan, table.concat(lines, '\r\n') .. '\r\n')
        retry(nil, nil, function()
          eq({ line(count), '' }, api.nvim_buf_get_lines(buf, -3, -1, true))
        end)
      end
      local function resize(cmd)
        command(cmd)
        wait_term_size(chan, api.nvim_win_get_height(0), 80)
      end
      print_lines(300)
      -- Moves `rows - 2` lines into history.
      resize('new | wincmd p | resize 2')
      api.nvim_chan_send(chan, '\027[3J')
      resize('resize ' .. (rows - 1))
      print_lines(300)
      -- Moves `rows - 3` more.
      resize('resize 2')
      eq(100 + rows + 2, api.nvim_buf_line_count(buf))
      resize('only')
      eq(100 + rows, api.nvim_buf_line_count(buf))
    end)
  end)

  -- A resize clears a prompt that the shell redraws (OSC 133 `redraw`), here `p$ ` and 90 `x`, which
  -- take 5 rows at 20 columns, 3 of them in history. Each cleared row stays a blank line of its own:
  -- rows that come back onto a larger screen come back one at a time, so the shell, which moves up
  -- as many rows as it drew, redraws the prompt where it was. The blank lines count as the one line
  -- that they were, so the resize deletes no old line, and once the shell has redrawn the prompt,
  -- history keeps 'scrollback' lines (#981).
  describe('clears a prompt in history #981', function()
    local x90 = ('x'):rep(90)
    local function osc133(s)
      return '\027]133;' .. s .. '\007'
    end
    local function prompt(redraw)
      return osc133('A;redraw=' .. redraw) .. 'p$ ' .. osc133('B') .. x90
    end
    -- What the shell sends after the resize: readline (`redraw=last`) clears each row on its way up
    -- to where it drew the prompt, zsh moves up and clears to the end of the screen.
    local function redraw_prompt(chan, redraw)
      local up = redraw == 'last' and '\r\027[K' .. ('\027[A\r\027[K'):rep(4) or '\027[4A\r\027[J'
      api.nvim_chan_send(chan, up .. prompt(redraw))
    end
    local function lines_from(first, last, ...)
      local lines = {}
      for i = first, last do
        table.insert(lines, ('L%02d'):format(i))
      end
      return vim.list_extend(lines, { ... })
    end
    local function expect_lines(buf, expected, msg)
      retry(nil, nil, function()
        local lines = api.nvim_buf_get_lines(buf, 0, -1, true)
        for i, line in ipairs(lines) do
          lines[i] = line:gsub('%s+$', '')
        end
        eq(expected, lines, msg)
      end)
    end
    -- A terminal 2 rows by 20 columns with 'scrollback' 10 and full history: `L22` to `L30` and the
    -- prompt's line.
    local function open_full(redraw)
      command('new | wincmd p | resize 2 | vnew | wincmd p | vertical resize 20')
      local buf = api.nvim_get_current_buf()
      local chan = open_term_with_input()
      api.nvim_set_option_value('scrollback', 10, { buf = buf })
      wait_term_size(chan, 2, 20)
      api.nvim_chan_send(chan, table.concat(lines_from(1, 30), '\r\n') .. '\r\n' .. prompt(redraw))
      expect_lines(buf, lines_from(22, 30, 'p$ ' .. x90))
      return buf, chan
    end
    local function resize(chan, cmd, rows, cols)
      command(cmd)
      wait_term_size(chan, rows, cols)
    end

    for _, redraw in ipairs({ '1', 'last' }) do
      it(('deletes no line, redraw=%s'):format(redraw), function()
        local cleared = lines_from(22, 30, '', '', '', '', '')
        for _, steps in ipairs({
          { { 'vertical resize 30', 2, 30 } },
          { { 'vertical resize 12', 2, 12 }, { 'vertical resize 20', 2, 20 } },
          { { 'vertical resize 30', 2, 30 }, { 'vertical resize 20', 2, 20 } },
          { { 'resize 6 | vertical resize 30', 6, 30 } },
        }) do
          clear()
          local buf, chan = open_full(redraw)
          for _, step in ipairs(steps) do
            resize(chan, unpack(step))
            expect_lines(buf, cleared, step[1])
          end
        end
      end)

      it(('gives the shell the rows of the prompt back, redraw=%s'):format(redraw), function()
        local buf, chan = open_full(redraw)
        resize(chan, 'resize 6 | vertical resize 30', 6, 30)
        redraw_prompt(chan, redraw)
        expect_lines(buf, lines_from(22, 30, 'p$ ' .. x90, ''))
      end)

      it(('keeps as many lines after the shell redraws, redraw=%s'):format(redraw), function()
        local buf, chan = open_full(redraw)
        resize(chan, 'vertical resize 30', 2, 30)
        redraw_prompt(chan, redraw)
        -- The new prompt is a line, and the 3 blank lines are one.
        expect_lines(buf, lines_from(23, 30, '', '', '', 'p$ ' .. x90))
        local function output(n)
          local lines = {}
          for i = 1, n do
            lines[i] = ('M%d'):format(i)
          end
          return lines
        end
        api.nvim_chan_send(chan, '\r\n' .. table.concat(output(9), '\r\n') .. '\r\n')
        expect_lines(
          buf,
          vim.list_extend({ '', '', '', 'p$ ' .. x90 }, vim.list_extend(output(9), { '' }))
        )
        -- They go together.
        api.nvim_chan_send(chan, 'M10\r\n')
        expect_lines(buf, vim.list_extend({ 'p$ ' .. x90 }, vim.list_extend(output(10), { '' })))
      end)

      -- Without a redraw, the rows of the prompt count as its one line wherever they go: into
      -- history with output, back onto a taller screen and into history again, through another
      -- re-wrap, and into history in the resize that clears them. A step is a resize (command,
      -- rows, columns) or a number of output lines `M<n>`, then the first of `L01` to `L30` that
      -- the buffer still holds before the 5 blank lines and the output so far.
      it(
        ('counts the rows of the prompt as one line wherever they go, redraw=%s'):format(redraw),
        function()
          for _, steps in ipairs({
            {
              { 'vertical resize 30', 2, 30, 22 },
              { 2, 22 },
              { 3, 25 },
              { 3, 28 },
            },
            { { 'resize 6 | vertical resize 30', 6, 30, 22 }, { 6, 22 }, { 3, 25 } },
            {
              { 'vertical resize 30', 2, 30, 22 },
              { 'resize 6', 6, 30, 22 },
              { 6, 22 },
              { 3, 25 },
            },
            {
              { 'vertical resize 30', 2, 30, 22 },
              { 'vertical resize 25', 2, 25, 22 },
              { 4, 24 },
              { 3, 27 },
            },
            {
              { 'resize 6', 6, 20 },
              { 'resize 2 | vertical resize 30', 2, 30, 22 },
              { 'resize 6', 6, 30, 22 },
              { 6, 22 },
              { 3, 25 },
            },
          }) do
            clear()
            local buf, chan = open_full(redraw)
            local m = 0
            local done = {}
            for _, step in ipairs(steps) do
              local first --- @type integer?
              if type(step[1]) == 'string' then
                resize(chan, step[1], step[2], step[3])
                first = step[4]
              else
                local out = {}
                for _ = 1, step[1] do
                  m = m + 1
                  out[#out + 1] = ('\r\nM%d'):format(m)
                end
                api.nvim_chan_send(chan, table.concat(out))
                first = step[2]
              end
              done[#done + 1] = type(step[1]) == 'string' and step[1]
                or ('%d lines'):format(step[1])
              if first then
                local expected = lines_from(first, 30, '', '', '', '', '')
                for i = 1, m do
                  expected[#expected + 1] = ('M%d'):format(i)
                end
                expect_lines(buf, expected, table.concat(done, ', '))
              end
            end
          end
        end
      )

      -- A program that writes over a row of the cleared prompt without erasing it leaves the row
      -- counting with the line above it, so history keeps one line more than 'scrollback', also
      -- after a re-wrap takes the row back from history. With `redraw=1` the next resize clears the
      -- row again.
      it(
        ('keeps counting a cleared row that a program writes over, redraw=%s'):format(redraw),
        function()
          local y40 = ('y'):rep(40)
          local buf, chan = open_full(redraw)
          resize(chan, 'vertical resize 30', 2, 30)
          api.nvim_chan_send(chan, '\r\027[A' .. y40 .. '\r\n')
          local written = lines_from(22, 30, '', '', '', y40, '')
          expect_lines(buf, written)
          local kept = redraw == 'last' and { '', '', '', y40, '' } or { '', '', '', '', '', '' }
          resize(chan, 'vertical resize 25', 2, 25)
          expect_lines(buf, lines_from(22, 30, unpack(kept)))
          resize(chan, 'vertical resize 30', 2, 30)
          expect_lines(buf, lines_from(22, 30, unpack(kept)))
          api.nvim_chan_send(chan, '\r\nM1\r\nM2')
          expect_lines(buf, vim.list_extend(lines_from(23, 30, unpack(kept)), { 'M1', 'M2' }))
          api.nvim_chan_send(chan, '\r\nM3\r\nM4\r\nM5')
          expect_lines(
            buf,
            vim.list_extend(lines_from(26, 30, unpack(kept)), { 'M1', 'M2', 'M3', 'M4', 'M5' })
          )
        end
      )
    end
  end)
end)

describe('pending scrollback line handling', function()
  local screen

  before_each(function()
    clear()
    screen = Screen.new(30, 7)
  end)

  it("does not crash after setting 'number' #14891", function()
    exec_lua [[
      local api = vim.api
      local buf = api.nvim_create_buf(true, true)
      local chan = api.nvim_open_term(buf, {})
      vim.wo.number = true
      api.nvim_chan_send(chan, ("a\n"):rep(11) .. "a")
      api.nvim_win_set_buf(0, buf)
    ]]
    screen:expect [[
      {8:  1 }^a                         |
      {8:  2 }a                         |
      {8:  3 }a                         |
      {8:  4 }a                         |
      {8:  5 }a                         |
      {8:  6 }a                         |
                                    |
    ]]
    feed('G')
    screen:expect [[
      {8:  7 }a                         |
      {8:  8 }a                         |
      {8:  9 }a                         |
      {8: 10 }a                         |
      {8: 11 }a                         |
      {8: 12 }^a                         |
                                    |
    ]]
    assert_alive()
  end)

  it('does not crash after nvim_buf_call #14891', function()
    exec_lua(
      [[
      local bufnr = vim.api.nvim_create_buf(false, true)
      local args = ...
      vim.api.nvim_buf_call(bufnr, function()
        vim.fn.jobstart(args, { term = true })
      end)
      vim.api.nvim_win_set_buf(0, bufnr)
      vim.cmd('startinsert')
    ]],
      is_os('win') and { 'cmd.exe', '/c', 'for /L %I in (1,1,12) do @echo hi' }
        or { 'printf', ('hi\n'):rep(12) }
    )
    screen:expect [[
      hi                            |*5
      ^[Process exited 0]            |
      {5:-- TERMINAL --}                |
    ]]
    assert_alive()
  end)

  it('does not crash after deleting buffer lines', function()
    local buf = api.nvim_get_current_buf()
    local chan = api.nvim_open_term(buf, {})
    api.nvim_chan_send(chan, ('a\n'):rep(11) .. 'a')
    screen:expect([[
      ^a                             |
      a                             |*5
                                    |
    ]])
    api.nvim_set_option_value('modifiable', true, { buf = buf })
    api.nvim_buf_set_lines(buf, 0, -1, true, {})
    screen:expect([[
      ^                              |
      {1:~                             }|*5
                                    |
    ]])
    api.nvim_chan_send(chan, ('\nb'):rep(11) .. '\n')
    screen:expect([[
      b                             |*5
      ^                              |
                                    |
    ]])
    assert_alive()
  end)
end)

describe('scrollback is correct', function()
  local screen --- @type test.functional.ui.screen
  local buf --- @type integer
  local win --- @type integer

  before_each(function()
    clear()
    screen = Screen.new(30, 7)
    screen:add_extra_attr_ids({
      [100] = { foreground = tonumber('0xe00000'), fg_indexed = true },
      [101] = { foreground = Screen.colors.White, background = Screen.colors.DarkGreen },
      [102] = {
        bold = true,
        foreground = Screen.colors.White,
        background = Screen.colors.DarkGreen,
      },
      [103] = { foreground = tonumber('0xcc6666'), fg_indexed = true },
    })
    api.nvim_buf_set_lines(0, 0, -1, true, { '\027[31mTEST\027[0m 0' })
    feed('yy99pG$<C-V>98kg<C-A>')
    screen:expect([[
      {18:^[}[31mTEST{18:^[}[0m 0             |
      {18:^[}[31mTEST{18:^[}[0m ^1             |
      {18:^[}[31mTEST{18:^[}[0m 2             |
      {18:^[}[31mTEST{18:^[}[0m 3             |
      {18:^[}[31mTEST{18:^[}[0m 4             |
      {18:^[}[31mTEST{18:^[}[0m 5             |
      99 lines changed              |
    ]])
    buf = api.nvim_get_current_buf()
    win = api.nvim_get_current_win()
    command('set winwidth=10 | 10vnew')
  end)

  local function check_buffer_lines(start, stop)
    local lines = api.nvim_buf_get_lines(buf, 0, -1, true)
    for i = start, stop do
      eq(('TEST %d'):format(i), lines[i - start + 1])
    end
    eq('', lines[#lines])
    eq(stop - start + 2, #lines)
  end

  local function check_common()
    feed('<C-W>lG')
    screen:expect([[
                │{103:TEST} 96            |
      {1:~         }│{103:TEST} 97            |
      {1:~         }│{103:TEST} 98            |
      {1:~         }│{103:TEST} 99            |
      {1:~         }│^                   |
      {2:[No Name]  }{102:[Scratch] [-]      }|
      99 lines changed              |
    ]])
  end

  it('with nvim_open_term() on buffer with fewer lines than scrollback', function()
    exec_lua(function()
      vim.api.nvim_open_term(buf, {})
      vim.api.nvim_win_set_cursor(win, { 3, 0 })
    end)
    screen:expect([[
      ^          │{103:TEST} 0             |
      {1:~         }│{103:TEST} 1             |
      {1:~         }│{103:TEST} 2             |
      {1:~         }│{103:TEST} 3             |
      {1:~         }│{103:TEST} 4             |
      {3:[No Name]  }{101:[Scratch] [-]      }|
      99 lines changed              |
    ]])
    eq({ 3, 0 }, api.nvim_win_get_cursor(win))
    check_buffer_lines(0, 99)
    check_common()
  end)

  it('with nvim_open_term() on buffer with more lines than scrollback', function()
    api.nvim_set_option_value('scrollback', 10, { buf = buf })
    exec_lua(function()
      vim.api.nvim_open_term(buf, {})
      vim.api.nvim_win_set_cursor(win, { 3, 3 })
    end)
    screen:expect([[
      ^          │{103:TEST} 86            |
      {1:~         }│{103:TEST} 87            |
      {1:~         }│{103:TEST} 88            |
      {1:~         }│{103:TEST} 89            |
      {1:~         }│{103:TEST} 90            |
      {3:[No Name]  }{101:[Scratch] [-]      }|
      99 lines changed              |
    ]])
    eq({ 1, 0 }, api.nvim_win_get_cursor(win))
    check_buffer_lines(86, 99)
    check_common()
  end)

  describe('when window height', function()
    before_each(function()
      feed('<C-W>lGV4kdgg')
      screen:try_resize(30, 20)
      command('botright 9new | wincmd p')
      exec_lua(function()
        vim.g.chan = vim.api.nvim_open_term(buf, {})
        vim.cmd('$')
      end)
      screen:expect([[
                  │{103:TEST} 88            |
        {1:~         }│{103:TEST} 89            |
        {1:~         }│{103:TEST} 90            |
        {1:~         }│{103:TEST} 91            |
        {1:~         }│{103:TEST} 92            |
        {1:~         }│{103:TEST} 93            |
        {1:~         }│{103:TEST} 94            |
        {1:~         }│^                   |
        {2:[No Name]  }{102:[Scratch] [-]      }|
                                      |
        {1:~                             }|*8
        {2:[No Name]                     }|
                                      |
      ]])
      check_buffer_lines(0, 94)
    end)

    local send_cmd = 'call chansend(g:chan, @")'

    describe('increases in the same refresh cycle as outputting lines', function()
      --- @type string[][]
      local perms = t.concat_tables(
        t.permutations({ 'resize +2', send_cmd }),
        t.permutations({ 'resize +4', 'resize -2', send_cmd }),
        t.permutations({ 'resize +6', 'resize -4', send_cmd })
      )
      assert(#perms == 2 + 6 + 6)
      local screen_final = [[
                  │{103:TEST} 91            |
        {1:~         }│{103:TEST} 92            |
        {1:~         }│{103:TEST} 93            |
        {1:~         }│{103:TEST} 94            |
        {1:~         }│{103:TEST} 95            |
        {1:~         }│{103:TEST} 96            |
        {1:~         }│{103:TEST} 97            |
        {1:~         }│{103:TEST} 98            |
        {1:~         }│{103:TEST} 99            |
        {1:~         }│^                   |
        {2:[No Name]  }{102:[Scratch] [-]      }|
                                      |
        {1:~                             }|*6
        {2:[No Name]                     }|
                                      |
      ]]

      for i, perm in ipairs(perms) do
        it(('permutation %d'):format(i), function()
          exec_lua(function()
            for _, cmd in ipairs(perm) do
              vim.cmd(cmd)
            end
          end)
          screen:expect(screen_final)
          check_buffer_lines(0, 99)
        end)
      end

      describe('with full scrollback,', function()
        before_each(function()
          api.nvim_set_option_value('scrollback', 6, { buf = buf })
          check_buffer_lines(82, 94)
        end)

        it('output first', function()
          command(send_cmd .. ' | resize +2')
          screen:expect(screen_final)
          check_buffer_lines(87, 99)
        end)

        -- The terminal gets the new size when its buffer is refreshed, after the output, as in
        -- upstream (#758), so the result is the same as when the output comes first.
        it('resize first', function()
          command('resize +2 | ' .. send_cmd)
          screen:expect(screen_final)
          check_buffer_lines(87, 99)
        end)
      end)
    end)

    describe('decreases in the same refresh cycle as outputting lines', function()
      --- @type string[][]
      local perms = t.concat_tables(
        t.permutations({ 'resize -2', send_cmd }),
        t.permutations({ 'resize -4', 'resize +2', send_cmd }),
        t.permutations({ 'resize -6', 'resize +4', send_cmd })
      )
      assert(#perms == 2 + 6 + 6)
      local screen_final = [[
                  │{103:TEST} 95            |
        {1:~         }│{103:TEST} 96            |
        {1:~         }│{103:TEST} 97            |
        {1:~         }│{103:TEST} 98            |
        {1:~         }│{103:TEST} 99            |
        {1:~         }│^                   |
        {2:[No Name]  }{102:[Scratch] [-]      }|
                                      |
        {1:~                             }|*10
        {2:[No Name]                     }|
                                      |
      ]]

      for i, perm in ipairs(perms) do
        it(('permutation %d'):format(i), function()
          exec_lua(function()
            for _, cmd in ipairs(perm) do
              vim.cmd(cmd)
            end
          end)
          screen:expect(screen_final)
          check_buffer_lines(0, 99)
        end)
      end
    end)

    describe("decreases by more than 'scrollback'", function()
      before_each(function()
        api.nvim_set_option_value('scrollback', 4, { buf = buf })
        check_buffer_lines(84, 94)
      end)

      local perms = {
        { send_cmd, 'resize -6' },
        { 'resize -6', send_cmd },
        { send_cmd, 'resize +6', 'resize -12' },
        { 'resize +6', send_cmd, 'resize -12' },
        { 'resize +6', 'resize -12', send_cmd },
      }
      local screen_final = [[
                  │{103:TEST} 99            |
        {1:~         }│^                   |
        {2:[No Name]  }{102:[Scratch] [-]      }|
                                      |
        {1:~                             }|*14
        {2:[No Name]                     }|
                                      |
      ]]

      -- Upstream keeps all the lines, since its limit is approximate. Nero keeps the lines that a
      -- terminal that stays 8 rows tall keeps: the resize to 2 rows deletes no line (#977).
      for i, perm in ipairs(perms) do
        it(('permutation %d'):format(i), function()
          exec_lua(function()
            for _, cmd in ipairs(perm) do
              vim.cmd(cmd)
            end
          end)
          screen:expect(screen_final)
          check_buffer_lines(89, 99)
        end)
      end
    end)
  end)
end)

describe('terminal width decreases', function()
  local text = {} --- @type string[]
  for i = 1, 20 do
    text[i] = ('%02d'):format(i) .. ('a'):rep(56) .. 'Z'
  end

  local buf, chan --- @type integer, integer

  before_each(function()
    clear()
    -- 80x9 terminal: 11 of the 20 lines go into history. After `40vsplit` (which adds a
    -- status line) it is 40x8, and lines 17-20 fill the screen.
    Screen.new(80, 10)
    buf = api.nvim_get_current_buf()
    chan = api.nvim_open_term(buf, {})
  end)

  --- Waits for the terminal's refresh at 40 columns, then checks that the buffer still has lines
  --- 1-20 whole: 1-11 in history from the output, 12-16 that the resize pushes there, and 17-20 on
  --- the screen. Each line that the program printed is one line, which the resize doesn't change
  --- (#971).
  local function expect_history_text()
    retry(nil, 5000, function()
      eq(text[20], api.nvim_buf_get_lines(buf, -2, -1, true)[1])
    end)
    tt.refresh_term(chan)
    eq(text, api.nvim_buf_get_lines(buf, 0, -1, true))
  end

  it('keeps the text of lines that the resize pushes into history #594', function()
    api.nvim_chan_send(chan, table.concat(text, '\r\n'))
    retry(nil, 5000, function()
      eq(text[20], api.nvim_buf_get_lines(buf, -2, -1, true)[1])
    end)
    command('40vsplit')
    expect_history_text()
  end)

  it('keeps the text of lines output in the same refresh cycle #594', function()
    exec_lua(function()
      vim.api.nvim_chan_send(chan, table.concat(text, '\r\n'))
      vim.cmd('40vsplit')
    end)
    expect_history_text()
  end)
end)

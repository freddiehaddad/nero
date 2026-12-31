local t = require('test.testutil')
local n = require('test.functional.testnvim')()
local Screen = require('test.functional.ui.screen')
local tt = require('test.functional.testterm')

local describe, it, before_each, finally = t.describe, t.it, t.before_each, t.finally
local assert_alive = n.assert_alive
local feed, clear = n.feed, n.clear
local poke_eventloop = n.poke_eventloop
local nvim_prog = n.nvim_prog
local eval, source = n.eval, n.source
local pcall_err = t.pcall_err
local eq, neq = t.eq, t.neq
local api = n.api
local retry = t.retry
local testprg = n.testprg
local write_file = t.write_file
local command = n.command
local matches = t.matches
local not_matches = t.not_matches
local exec_lua = n.exec_lua
local sleep = vim.uv.sleep
local fn = n.fn
local is_os = t.is_os
local skip = t.skip

--- Opens a terminal with `nvim_open_term()` in the current window, whose `on_input` appends what
--- the terminal sends to `_G.input_data`. Returns its channel.
local function open_term_with_input()
  return exec_lua(function()
    _G.input_data = ''
    return vim.api.nvim_open_term(0, {
      on_input = function(_, _, _, data)
        _G.input_data = _G.input_data .. data
      end,
    })
  end)
end

--- Waits until the terminal of `chan`, whose `on_input` appends to `_G.input_data` as
--- `open_term_with_input()` makes it, is `rows` rows high and `cols` columns wide, and empties
--- `_G.input_data`. The windows resize a terminal when its buffer is refreshed (#758). Setting mode
--- 2048 reports the size at once, and resetting it turns the reports off again; neither moves the
--- cursor or changes the saved cursor.
local function wait_term_size(chan, rows, cols)
  retry(nil, nil, function()
    exec_lua('_G.input_data = ""')
    api.nvim_chan_send(chan, '\027[?2048h\027[?2048l')
    poke_eventloop()
    eq(('\027[48;%d;%d;0;0t'):format(rows, cols), exec_lua('return _G.input_data'))
  end)
  exec_lua('_G.input_data = ""')
end

--- Sends `data` to a new terminal in the current window, widens the terminal to 120 columns and
--- waits until the buffer's first lines, without trailing blanks, are `want`.
local function expect_widened(data, want)
  clear()
  local chan = open_term_with_input()
  api.nvim_chan_send(chan, data)
  poke_eventloop()
  command('set columns=120')
  wait_term_size(chan, api.nvim_win_get_height(0), 120)
  retry(nil, nil, function()
    local got = api.nvim_buf_get_lines(0, 0, #want, false)
    for i, l in ipairs(got) do
      got[i] = l:gsub('%s+$', '')
    end
    eq(want, got, vim.inspect(data))
  end)
end

describe(':terminal buffer', function()
  local screen

  before_each(function()
    clear()
    command('set modifiable swapfile undolevels=20')
    screen = tt.setup_screen()
  end)

  it('terminal-mode forces various options', function()
    local expr =
      '[&l:cursorlineopt, &l:cursorline, &l:cursorcolumn, &l:scrolloff, &l:sidescrolloff]'

    feed([[<C-\><C-N>]])
    command('setlocal cursorline cursorlineopt=both cursorcolumn scrolloff=4 sidescrolloff=7')
    eq({ 'both', 1, 1, 4, 7 }, eval(expr))
    eq('nt', eval('mode(1)'))

    -- Enter Terminal mode ("insert" mode in :terminal).
    feed('i')
    eq('t', eval('mode(1)'))
    eq({ 'number', 1, 0, 0, 0 }, eval(expr))

    -- Return to Normal mode.
    feed([[<C-\><C-N>]])
    eq('nt', eval('mode(1)'))
    eq({ 'both', 1, 1, 4, 7 }, eval(expr))

    -- Enter Terminal mode again.
    feed('i')
    eq('t', eval('mode(1)'))
    eq({ 'number', 1, 0, 0, 0 }, eval(expr))

    -- Delete the terminal buffer and return to the previous buffer.
    command('bwipe!')
    feed('<Ignore>') -- Add input to separate two RPC requests
    eq('n', eval('mode(1)'))
    -- Window options in the old buffer should be unchanged. #37484
    eq({ 'both', 0, 0, -1, -1 }, eval(expr))
  end)

  it('terminal-mode does not change cursorlineopt if cursorline is disabled', function()
    feed([[<C-\><C-N>]])
    command('setlocal nocursorline cursorlineopt=both')
    feed('i')
    eq({ 0, 'both' }, eval('[&l:cursorline, &l:cursorlineopt]'))
  end)

  it('terminal-mode disables cursorline when cursorlineopt is only set to "line"', function()
    feed([[<C-\><C-N>]])
    command('setlocal cursorline cursorlineopt=line')
    feed('i')
    eq({ 0, 'line' }, eval('[&l:cursorline, &l:cursorlineopt]'))
  end)

  describe('swap and undo', function()
    before_each(function()
      feed('<c-\\><c-n>')
      screen:expect([[
        tty ready                                         |
        ^                                                  |
                                                          |*5
      ]])
    end)

    it('does not create swap files', function()
      eq('No swap file', n.exec_capture('swapname'))
    end)

    it('does not create undo files', function()
      local undofile = api.nvim_eval('undofile(bufname("%"))')
      eq(nil, io.open(undofile))
    end)
  end)

  it('cannot be modified directly', function()
    feed('<c-\\><c-n>dd')
    screen:expect([[
      tty ready                                         |
      ^                                                  |
                                                        |*4
      {101:E21: Cannot make changes, 'modifiable' is off}     |
    ]])
  end)

  it('sends data to the terminal when the "put" operator is used', function()
    feed('<c-\\><c-n>gg"ayj')
    fn.setreg('a', 'appended ' .. fn.getreg('a'))
    feed('"ap"ap')
    screen:expect([[
      ^tty ready                                         |
      appended tty ready                                |*2
                                                        |*4
    ]])
    -- operator count is also taken into consideration
    feed('3"ap')
    screen:expect([[
      ^tty ready                                         |
      appended tty ready                                |*5
                                                        |
    ]])
    -- pasting expression register shouldn't leak memory
    feed([["="abcd\nefghi"<CR>pi]])
    screen:expect([[
      appended tty ready                                |*4
      abcd                                              |
      efghi^                                             |
      {5:-- TERMINAL --}                                    |
    ]])
  end)

  it('sends data to the terminal when the ":put" command is used', function()
    feed('<c-\\><c-n>gg"ayj')
    fn.setreg('a', 'appended ' .. fn.getreg('a'))
    feed(':put a<CR>')
    screen:expect([[
      ^tty ready                                         |
      appended tty ready                                |
                                                        |*4
      :put a                                            |
    ]])
    -- line argument is only used to move the cursor
    feed(':6put a<CR>')
    screen:expect([[
      tty ready                                         |
      appended tty ready                                |*2
                                                        |*2
      ^                                                  |
      :6put a                                           |
    ]])
  end)

  describe('in the sandbox', function()
    before_each(function()
      feed('<c-\\><c-n>gg')
      source([[
        call setreg('a', 'hello', 'c')
        call setreg('b', 'world', 'c')
        let g:tp = []
        autocmd TextPutPre * call add(g:tp, 'Pre')
        autocmd TextPutPost * call add(g:tp, 'Post')
      ]])
    end)

    for _, cmd in ipairs({
      [[sandbox normal! "ap]],
      [[sandbox normal! "aP]],
      [[sandbox exe 'call setreg("a", "chosen\n", "c") | normal! "ap']],
    }) do
      it(('refuses to send data to the terminal with %s'):format(cmd), function()
        eq('Vim(normal):E48: Not allowed in sandbox', pcall_err(command, cmd))
        -- The job echoes its input in order, so it received nothing before "world".
        feed('"bp')
        screen:expect([[
          ^tty ready                                         |
          world                                             |
                                                            |*5
        ]])
        -- Only the put of "world" fired TextPut events.
        eq({ 'Pre', 'Post' }, eval('g:tp'))
      end)
    end

    it('refuses to send data to the terminal with a Visual put', function()
      -- A Visual put first fails to delete the selection, with E21, so check the last error.
      command([[sandbox silent! normal! v"ap]])
      eq('E48: Not allowed in sandbox', eval('v:errmsg'))
      feed('<Esc>"bp')
      screen:expect([[
        ^tty ready                                         |
        world                                             |
                                                          |*5
      ]])
      eq({ 'Pre', 'Post' }, eval('g:tp'))
    end)
  end)

  it('can be deleted', function()
    feed('<c-\\><c-n>:bd!<cr>')
    screen:expect([[
      ^                                                  |
      {100:~                                                 }|*5
      :bd!                                              |
    ]])
    feed(':bnext<CR>')
    screen:expect([[
      ^                                                  |
      {100:~                                                 }|*5
      :bnext                                            |
    ]])
  end)

  it('handles loss of focus gracefully', function()
    -- Change the statusline to avoid printing the file name, which varies.
    api.nvim_set_option_value('statusline', '==========', {})

    -- Save the buffer number of the terminal for later testing.
    local tbuf = eval('bufnr("%")')
    local exitcmd = is_os('win') and "['cmd', '/c', 'exit']" or "['sh', '-c', 'exit']"
    source([[
    function! SplitWindow(id, data, event)
      new
      call feedkeys("iabc\<Esc>")
    endfunction

    startinsert
    call jobstart(]] .. exitcmd .. [[, {'on_exit': function("SplitWindow")})
    call feedkeys("\<C-\>", 't')  " vim will expect <C-n>, but be exited out of
                                  " the terminal before it can be entered.
    ]])

    -- We should be in a new buffer now.
    screen:expect([[
      ab^c                                               |
      {100:~                                                 }|
      {3:==========                                        }|
      rows: 2, cols: 50                                 |
                                                        |
      {119:==========                                        }|
                                                        |
    ]])

    neq(tbuf, eval('bufnr("%")'))
    command('quit!') -- Should exit the new window, not the terminal.
    eq(tbuf, eval('bufnr("%")'))
  end)

  describe('handles confirmations', function()
    it('with :confirm', function()
      feed('<c-\\><c-n>')
      feed(':confirm bdelete<CR>')
      screen:expect { any = 'Close "term://' }
    end)

    it('with &confirm', function()
      feed('<c-\\><c-n>')
      feed(':bdelete<CR>')
      screen:expect { any = 'E89' }
      feed('<cr>')
      eq('terminal', eval('&buftype'))
      feed(':set confirm | bdelete<CR>')
      screen:expect { any = 'Close "term://' }
      feed('y')
      neq('terminal', eval('&buftype'))
    end)
  end)

  it('it works with set rightleft #11438', function()
    local columns = eval('&columns')
    feed(string.rep('a', columns))
    command('set rightleft')
    screen:expect([[
                                               ydaer ytt|
      ^aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa|
                                                        |*4
      {5:-- TERMINAL --}                                    |
    ]])
    command('bdelete!')
  end)

  it('requires bang (!) to close a running job #15402', function()
    eq('Vim(wqall):E948: Job still running (add ! to end the job)', pcall_err(command, 'wqall'))
    command('redir => g:wqall_out | silent! wqall | redir END')
    matches('E948:', api.nvim_get_var('wqall_out'))
    not_matches('E676:', api.nvim_get_var('wqall_out'))
    for _, cmd in ipairs({ 'bdelete', '%bdelete', 'bwipeout', 'bunload' }) do
      matches(
        '^Vim%('
          .. cmd:gsub('%%', '')
          .. '%):E89: term://.*tty%-test.* will be killed %(add %! to override%)$',
        pcall_err(command, cmd)
      )
    end
    command('call jobstop(&channel)')
    assert(0 >= eval('jobwait([&channel], 1000)[0]'))
    command('bdelete')
  end)

  it(':wqall! closes a running job', function()
    n.expect_exit(command, 'wqall!')
  end)

  it('stops running jobs with :quit', function()
    -- Open in a new window to avoid terminating the nvim instance
    command('split')
    command('terminal')
    command('set nohidden')
    command('quit')
  end)

  it('does not segfault when pasting empty register #13955', function()
    feed('<c-\\><c-n>')
    command('put a') -- register a is empty
    n.assert_alive()
  end)

  it([[can use temporary normal mode <c-\><c-o>]], function()
    eq('t', fn.mode(1))
    feed [[<c-\><c-o>]]
    screen:expect([[
      tty ready                                         |
      ^                                                  |
                                                        |*4
      {5:-- (terminal) --}                                  |
    ]])
    eq('ntT', fn.mode(1))

    feed [[:let g:x = 17]]
    screen:expect([[
      tty ready                                         |
                                                        |*5
      :let g:x = 17^                                     |
    ]])

    feed [[<cr>]]
    screen:expect([[
      tty ready                                         |
      ^                                                  |
                                                        |*4
      {5:-- TERMINAL --}                                    |
    ]])
    eq('t', fn.mode(1))
  end)

  it('is refreshed with partial mappings in Terminal mode #9167', function()
    command([[set timeoutlen=20000 | tnoremap jk <C-\><C-N>]])
    feed('j') -- Won't reach the terminal until the next character is typed
    screen:expect_unchanged()
    feed('j') -- Refresh scheduled for the first 'j' but not processed
    screen:expect_unchanged()
    for i = 1, 10 do
      eq({ mode = 't', blocking = true }, api.nvim_get_mode())
      -- Wait for the previously scheduled refresh timer to arrive. Must comfortably exceed
      -- terminal.c REFRESH_DELAY *plus* PTY echo round-trip; else the refresh isn't queued before
      -- the next key and, since a partial mapping never drains main_loop.events, screen is stale.
      vim.uv.sleep(50)
      feed('j') -- Refresh scheduled for the last 'j' and processed for the one before
      screen:expect(([[
        tty ready                                         |
        %s^%s|
                                                          |*4
        {5:-- TERMINAL --}                                    |
      ]]):format(('j'):rep(i), (' '):rep(50 - i)))
    end
    feed('l') -- No partial mapping, so all pending refreshes should be processed
    screen:expect([[
      tty ready                                         |
      jjjjjjjjjjjjl^                                     |
                                                        |*4
      {5:-- TERMINAL --}                                    |
    ]])
  end)

  it('is refreshed with partial mappings in Normal mode', function()
    command('set timeoutlen=20000 | nnoremap jk :')
    command('nnoremap j <Cmd>call chansend(&channel, "j")<CR>')
    feed([[<C-\><C-N>]])
    screen:expect([[
      tty ready                                         |
      ^                                                  |
                                                        |*5
    ]])
    feed('j') -- Won't reach the terminal until the next character is typed
    screen:expect_unchanged()
    feed('j') -- Refresh scheduled for the first 'j' but not processed
    screen:expect_unchanged()
    for i = 1, 10 do
      eq({ mode = 'nt', blocking = true }, api.nvim_get_mode())
      -- Wait for the previously scheduled refresh timer to arrive. Must comfortably exceed
      -- terminal.c REFRESH_DELAY *plus* PTY echo round-trip; else the refresh isn't queued before
      -- the next key and, since a partial mapping never drains main_loop.events, screen is stale.
      vim.uv.sleep(50)
      feed('j') -- Refresh scheduled for the last 'j' and processed for the one before
      screen:expect(([[
        tty ready                                         |
        ^%s%s|
                                                          |*5
      ]]):format(('j'):rep(i), (' '):rep(50 - i)))
    end
    feed('l') -- No partial mapping, so all pending refreshes should be processed
    screen:expect([[
      tty ready                                         |
      j^jjjjjjjjjjj                                      |
                                                        |*5
    ]])
  end)

  it('writing to an existing file with :w fails #13549', function()
    eq(
      'Vim(write):E13: File exists (add ! to override)',
      pcall_err(command, 'write test/functional/fixtures/tty-test.rs')
    )
  end)

  it('external interrupt (got_int) does not hang #20726', function()
    eq({ mode = 't', blocking = false }, api.nvim_get_mode())
    command('call timer_start(0, {-> interrupt()})')
    feed('<Ignore>') -- Add input to separate two RPC requests
    eq({ mode = 't', blocking = false }, api.nvim_get_mode())
    feed([[<C-\><C-N>]])
    eq({ mode = 'nt', blocking = false }, api.nvim_get_mode())
    command('bd!')
  end)

  it('correct size when switching buffers', function()
    local term_buf = api.nvim_get_current_buf()
    command('file foo | enew | vsplit')
    api.nvim_set_current_buf(term_buf)
    screen:expect([[
      tty ready                │                        |
      ^rows: 5, cols: 25        │{100:~                       }|
                               │{100:~                       }|*3
      {120:foo [-]                   }{2:[No Name]               }|
                                                        |
    ]])

    feed('<C-^><C-W><C-O><C-^>')
    screen:expect([[
      tty ready                                         |
      ^rows: 5, cols: 25                                 |
      rows: 6, cols: 50                                 |
                                                        |*4
    ]])
  end)

  it('reports focus notifications when requested', function()
    feed([[<C-\><C-N>]])
    exec_lua(function()
      local function new_test_term()
        local chan = vim.api.nvim_open_term(0, {
          on_input = function(_, term, buf, data)
            if data == '\27[I' then
              vim.b[buf].term_focused = true
              vim.api.nvim_chan_send(term, 'focused\n')
            elseif data == '\27[O' then
              vim.b[buf].term_focused = false
              vim.api.nvim_chan_send(term, 'unfocused\n')
            end
          end,
        })
        vim.b.term_focused = false
        vim.api.nvim_chan_send(chan, '\27[?1004h') -- Enable focus reporting
      end

      vim.cmd 'edit bar'
      new_test_term()
      vim.cmd 'vnew foo'
      new_test_term()
      vim.cmd 'vsplit'
    end)
    screen:expect([[
      ^                    │              │              |
                          │              │              |*4
      {120:foo [-]              }{119:foo [-]        bar [-]       }|
                                                        |
    ]])

    -- TermEnter/Leave happens *after* entering/leaving terminal mode, so focus should've changed
    -- already by the time these events run.
    exec_lua(function()
      _G.last_event = nil
      vim.api.nvim_create_autocmd({ 'TermEnter', 'TermLeave' }, {
        callback = function(ev)
          _G.last_event = ev.event
            .. ' '
            .. vim.fs.basename(ev.file)
            .. ' '
            .. tostring(vim.b[ev.buf].term_focused)
        end,
      })
    end)

    feed('i')
    screen:expect([[
      focused             │focused       │              |
      ^                    │              │              |
                          │              │              |*3
      {120:foo [-]              }{119:foo [-]        bar [-]       }|
      {5:-- TERMINAL --}                                    |
    ]])
    eq('TermEnter foo true', exec_lua('return _G.last_event'))

    -- Next window has the same terminal; no new notifications.
    command('wincmd w')
    screen:expect([[
      focused             │focused             │        |
                          │^                    │        |
                          │                    │        |*3
      {119:foo [-]              }{120:foo [-]              }{119:bar [-] }|
      {5:-- TERMINAL --}                                    |
    ]])
    -- Next window has a different terminal; expect new unfocus and focus notifications. The middle
    -- window, narrower than its terminal, wraps the line (#943).
    command('wincmd w')
    screen:expect([[
      focused             │focused │focused             |
      unfocused           │unfocuse│^                    |
                          │d       │                    |
                          │        │                    |*2
      {119:foo [-]              foo [-]  }{120:bar [-]             }|
      {5:-- TERMINAL --}                                    |
    ]])
    -- Leaving terminal mode; expect a new unfocus notification.
    feed([[<C-\><C-N>]])
    screen:expect([[
      focused             │focused │focused             |
      unfocused           │unfocuse│unfocused           |
                          │d       │^                    |
                          │        │                    |*2
      {119:foo [-]              foo [-]  }{120:bar [-]             }|
                                                        |
    ]])
    eq('TermLeave bar false', exec_lua('return _G.last_event'))
  end)

  it('no crash with race between buffer close and OSC 2', function()
    skip(is_os('win'), 'tty-test cannot forward OSC 2 on Windows?')
    exec_lua(function()
      vim.api.nvim_chan_send(vim.bo.channel, '\027]2;SOME_TITLE\007')
    end)
    retry(nil, 4000, function()
      eq('SOME_TITLE', api.nvim_buf_get_var(0, 'term_title'))
    end)
    screen:expect_unchanged()
    --- @type string
    local title_before_del = exec_lua(function()
      vim.wait(10) -- Ensure there are no pending events so that a write isn't queued.
      vim.api.nvim_chan_send(vim.bo.channel, '\027]2;OTHER_TITLE\007')
      vim.uv.sleep(50) -- Block the event loop and wait for tty-test to forward OSC 2.
      local term_title = vim.b.term_title
      vim.api.nvim_buf_delete(0, { force = true })
      vim.wait(10, nil, nil, true) -- Process fast events only.
      return term_title
    end)
    -- Title isn't changed until the second vim.wait().
    eq('SOME_TITLE', title_before_del)
    screen:expect([[
      ^                                                  |
      {100:~                                                 }|*5
                                                        |
    ]])
    assert_alive()
  end)

  it('lets a b:term_title watcher use terminals when the job sets the title #531', function()
    skip(is_os('win'), 'tty-test cannot forward OSC 2 on Windows?')
    command(
      [[call dictwatcheradd(b:, 'term_title', {-> [execute('redraw'), nvim_open_term(nvim_create_buf(v:false, v:true), {})]})]]
    )
    exec_lua(function()
      vim.api.nvim_chan_send(vim.bo.channel, '\027]2;SOME_TITLE\007')
    end)
    retry(nil, 4000, function()
      eq('SOME_TITLE', api.nvim_buf_get_var(0, 'term_title'))
    end)
    assert_alive()
  end)

  describe('handles suspended PTY process', function()
    if skip(is_os('win'), 'N/A for Windows') then
      return
    end

    --- @param external_resume boolean
    local function test_term_process_suspend_resume(external_resume)
      command('set mousemodel=extend')
      local pid = eval('jobpid(&channel)')
      vim.uv.kill(pid, 'sigstop')
      -- In Terminal mode the cursor is at the "[Process suspended]" text to hint that
      -- pressing a key will change the suspended state.
      local s0 = [[
        tty ready                                         |
                                                          |*4
        ^[Process suspended]                               |
        {5:-- TERMINAL --}                                    |
      ]]
      screen:expect(s0)
      feed([[<C-\><C-N>]])
      -- Returning to Normal mode puts the cursor at its previous position as that's
      -- closer to the terminal output, making it easier for the user to copy.
      screen:expect([[
        tty ready                                         |
        ^                                                  |
                                                          |*3
        [Process suspended]                               |
                                                          |
      ]])
      feed('i')
      screen:expect(s0)
      command('set laststatus=0 | botright vsplit')
      screen:expect([[
        tty ready               │tty ready                |
                                │                         |*4
        [Process suspended]     │^[Process suspended]      |
        {5:-- TERMINAL --}                                    |
      ]])
      -- Resize is detected by the process on resume.
      if external_resume then
        vim.uv.kill(pid, 'sigcont')
      else
        feed('a')
      end
      screen:expect([[
        tty ready               │tty ready                |
        rows: 6, cols: 25       │rows: 6, cols: 25        |
                                │^                         |
                                │                         |*3
        {5:-- TERMINAL --}                                    |
      ]])
      tt.enable_mouse()
      tt.feed_data('mouse enabled\n\n\n\n')
      screen:expect([[
        rows: 6, cols: 25       │rows: 6, cols: 25        |
        mouse enabled           │mouse enabled            |
                                │                         |*3
                                │^                         |
        {5:-- TERMINAL --}                                    |
      ]])
      api.nvim_input_mouse('right', 'press', '', 0, 0, 25)
      screen:expect({ any = vim.pesc('"!!^') })
      api.nvim_input_mouse('right', 'release', '', 0, 0, 25)
      screen:expect({ any = vim.pesc('#!!^') })
      vim.uv.kill(pid, 'sigstop')
      local s1 = [[
        rows: 6, cols: 25       │rows: 6, cols: 25        |
        mouse enabled           │mouse enabled            |
                                │                         |*3
        [Process suspended]     │^[Process suspended]      |
        {5:-- TERMINAL --}                                    |
      ]]
      screen:expect(s1)
      -- Mouse isn't forwarded when process is suspended.
      api.nvim_input_mouse('right', 'press', '', 0, 1, 27)
      api.nvim_input_mouse('right', 'release', '', 0, 1, 27)
      screen:expect([[
        rows: 6, cols: 25       │rows: 6, cols: 25        |
        mo{108:use enabled}           │mo{108:^use enabled}            |
        {108: }                       │{108: }                        |*3
        [Process suspended]     │[Process suspended]      |
        {5:-- VISUAL --}                                      |
      ]])
      feed('<Esc>i')
      screen:expect(s1)
      if external_resume then
        vim.uv.kill(pid, 'sigcont')
      else
        feed('a')
      end
      screen:expect([[
        rows: 6, cols: 25       │rows: 6, cols: 25        |
        mouse enabled           │mouse enabled            |
                                │                         |*3
        #!!                     │#!!^                      |
        {5:-- TERMINAL --}                                    |
      ]])
      -- Mouse is forwarded after process is resumed.
      api.nvim_input_mouse('right', 'press', '', 0, 0, 28)
      screen:expect({ any = vim.pesc('"$!^') })
      api.nvim_input_mouse('right', 'release', '', 0, 0, 28)
      screen:expect({ any = vim.pesc('#$!^') })
    end

    it('resumed by an external signal', function()
      skip(is_os('mac'), 'FIXME: does not work on macOS')
      test_term_process_suspend_resume(true)
    end)

    it('resumed by pressing a key', function()
      test_term_process_suspend_resume(false)
    end)
  end)
end)

describe(':terminal buffer', function()
  before_each(clear)

  -- A character that the editor can't print takes one cell, though the editor draws it as its
  -- code, so the program and the terminal agree where the text after it goes (#924).
  it('gives a character drawn as its code one cell #924', function()
    local screen = Screen.new(30, 4)
    local chan = open_term_with_input()
    -- U+FFFF, U+FFF9 and U+070F, which the terminal draws as one mark each (#874). U+070F is
    -- prepended, which would join d.
    local text = 'a\239\191\191b\239\191\185c\220\143d'
    api.nvim_chan_send(chan, text .. '\027[6n')
    retry(nil, nil, function()
      eq('\027[1;8R', exec_lua('return _G.input_data'))
      eq({ text }, api.nvim_buf_get_lines(0, 0, 1, true))
    end)
    screen:expect([[
      ^a{18:?}b{18:?}c{18:?}d                       |
                                    |*3
    ]])
    -- In Terminal mode the cursor is on the character of the program's cursor, b in cell 2.
    feed('i')
    api.nvim_chan_send(chan, '\027[3G')
    screen:expect([[
      a{18:?}^b{18:?}c{18:?}d                       |
                                    |*2
      {5:-- TERMINAL --}                |
    ]])
    eq({ 1, 4 }, api.nvim_win_get_cursor(0))
    -- A combining mark still joins U+070F, U+0600, a printable prepended character, still joins
    -- the character after it, and U+200D still joins an emoji sequence: 1, 1, 1, 2 and 1 cells.
    exec_lua('_G.input_data = ""')
    api.nvim_chan_send(
      chan,
      '\r\n\220\143\204\129x\216\1281\240\159\145\168\226\128\141\240\159\145\169y\027[6n'
    )
    retry(nil, nil, function()
      eq('\027[2;7R', exec_lua('return _G.input_data'))
    end)
    -- A cell past the text is past the end of the line in Terminal mode, on its last character in
    -- Normal mode, and in the cell before it with 'virtualedit'.
    api.nvim_chan_send(chan, '\r\nab\027[6G')
    retry(nil, nil, function()
      eq({ 'ab' }, api.nvim_buf_get_lines(0, 2, 3, true))
      eq({ 0, 3, 3, 3 }, { unpack(fn.getcurpos(), 1, 4) })
    end)
    feed([[<C-\><C-N>]])
    eq({ 0, 3, 2, 0 }, { unpack(fn.getcurpos(), 1, 4) })
    command('set virtualedit=all')
    feed([[i<C-\><C-N>]])
    eq({ 0, 3, 3, 2 }, { unpack(fn.getcurpos(), 1, 4) })
    command('set virtualedit&')
    -- On a line that the user changed, the cursor goes to the character in the program's cell,
    -- counting the cells of the line's own text as the terminal does: b in cell 1 of ébc, and b
    -- in cell 2 of x<U+FFFF>b.
    feed('i')
    api.nvim_chan_send(chan, '\r\nabc\027[2G')
    retry(nil, nil, function()
      eq({ 'abc' }, api.nvim_buf_get_lines(0, 3, 4, true))
    end)
    feed([[<C-\><C-N>]])
    command('setlocal modifiable')
    api.nvim_buf_set_lines(0, 3, 4, true, { '\195\169bc' })
    feed('i')
    eq({ 4, 2 }, api.nvim_win_get_cursor(0))
    api.nvim_chan_send(chan, '\r\na\239\191\191b\027[3G')
    retry(nil, nil, function()
      eq({ 'a\239\191\191b' }, api.nvim_buf_get_lines(0, 4, 5, true))
    end)
    feed([[<C-\><C-N>]])
    api.nvim_buf_set_lines(0, 4, 5, true, { 'x\239\191\191b' })
    feed('i')
    eq({ 5, 4 }, api.nvim_win_get_cursor(0))
    -- In Normal mode, the cell before: U+FFFF.
    feed([[<C-\><C-N>]])
    eq({ 5, 1 }, api.nvim_win_get_cursor(0))
    -- A wide character takes two cells, and lam and alef, which the terminal combines, one.
    feed('i')
    api.nvim_chan_send(chan, '\r\n\229\173\151b\027[3G')
    retry(nil, nil, function()
      eq({ '\229\173\151b' }, api.nvim_buf_get_lines(0, 5, 6, true))
    end)
    feed([[<C-\><C-N>]])
    api.nvim_buf_set_lines(0, 5, 6, true, { '\229\173\151c' })
    feed('i')
    eq({ 6, 3 }, api.nvim_win_get_cursor(0))
    api.nvim_chan_send(chan, '\r\n\217\132\216\167b\027[2G')
    retry(nil, nil, function()
      eq({ '\217\132\216\167b' }, api.nvim_buf_get_lines(0, 6, 7, true))
      eq({ 7, 4 }, api.nvim_win_get_cursor(0))
    end)
    feed([[<C-\><C-N>]])
    api.nvim_buf_set_lines(0, 6, 7, true, { '\217\132\216\167c' })
    feed('i')
    eq({ 7, 4 }, api.nvim_win_get_cursor(0))
    -- A line that the user didn't change keeps the cells that the program's characters took when
    -- it wrote them: U+03B1 took one cell, so b is in cell 1, though U+03B1 then takes two.
    api.nvim_chan_send(chan, '\r\n\206\177b')
    retry(nil, nil, function()
      eq({ '\206\177b' }, api.nvim_buf_get_lines(0, 7, 8, true))
    end)
    fn.setcellwidths({ { 0x3b1, 0x3b1, 2 } })
    eq(3, fn.strdisplaywidth('\206\177b'))
    api.nvim_chan_send(chan, '\027[2G')
    retry(nil, nil, function()
      eq({ 8, 2 }, api.nvim_win_get_cursor(0))
    end)
  end)

  -- A character takes as many cells as the window draws it in, with 'ambiwidth' and
  -- setcellwidths(), so the window shows the terminal's grid: a program that counts the same
  -- widths, such as the editor itself run in the terminal, gets its text, colors and mouse clicks
  -- where the window shows them. Neovim master's terminal gives such characters its own widths
  -- instead (#835).
  it("gives a character the cells of 'ambiwidth' and setcellwidths() #835", function()
    local screen = Screen.new(12, 5)
    screen:add_extra_attr_ids({
      [100] = { foreground = tonumber('0xcc6666'), fg_indexed = true },
    })
    command('set mouse=a')
    fn.setcellwidths({ { 0x2713, 0x2713, 2 } })
    command('set ambiwidth=double')
    local chan = open_term_with_input()
    -- U+2713, which setcellwidths() makes two cells wide, and U+2500, which 'ambiwidth' does, each
    -- followed by a move to cell 3, X and a red R.
    api.nvim_chan_send(
      chan,
      '\027[?1000h\027[?1006h\226\156\147\027[3GX\027[31mR\027[m'
        .. '\r\n\226\148\128\027[3GX\027[31mR\027[m\027[6n'
    )
    retry(nil, nil, function()
      eq('\027[2;5R', exec_lua('return _G.input_data'))
      eq({ '\226\156\147XR', '\226\148\128XR' }, api.nvim_buf_get_lines(0, 0, 2, true))
    end)
    screen:expect([[
      ^✓X{100:R}        |
      ─X{100:R}        |
                  |*3
    ]])
    -- A click on X or R gives the cell that the terminal gave it.
    feed('i')
    for _, click in ipairs({ { 0, 2, 3, 1 }, { 1, 3, 4, 2 } }) do
      exec_lua('_G.input_data = ""')
      api.nvim_input_mouse('left', 'press', '', 0, click[1], click[2])
      api.nvim_input_mouse('left', 'release', '', 0, click[1], click[2])
      local cell = click[3] .. ';' .. click[4]
      retry(nil, nil, function()
        eq('\027[<0;' .. cell .. 'M\027[<0;' .. cell .. 'm', exec_lua('return _G.input_data'))
      end)
    end
    -- A program that counts U+2500 as one cell, as glibc's wcwidth() does, writes over the text
    -- after it, as in a terminal set to wide ambiguous characters (xterm's -cjk_width).
    api.nvim_chan_send(chan, '\r\n\226\148\128X\027[3GY')
    retry(nil, nil, function()
      eq({ '\226\148\128Y' }, api.nvim_buf_get_lines(0, 2, 3, true))
    end)
  end)

  -- With 'wrap', a cursor past the end of a line stays on the rows of the line, no further than
  -- the right edge of its last row, as with 'virtualedit' in any buffer (#944).
  it('keeps a cursor past a line on its rows with wrap #944', function()
    local screen = Screen.new(41, 7)
    local chan = api.nvim_open_term(0, {})
    command('setlocal wrap')
    command('vsplit')
    command('vertical resize 10')
    feed('i')
    -- Window row, window column, virtcol('.') and the columns past the end of the line.
    local function pos()
      return exec_lua(function()
        return { vim.fn.winline(), vim.fn.wincol(), vim.fn.virtcol('.'), vim.fn.getcurpos()[4] }
      end)
    end
    local function cursor(output, expected)
      api.nvim_chan_send(chan, output)
      retry(nil, nil, function()
        eq(expected, pos())
      end)
    end
    -- Cell 24 is on the right edge of the first row.
    cursor('$ \027[25G', { 1, 10, 10, 7 })
    screen:add_extra_attr_ids({
      [100] = {
        background = Screen.colors.DarkGreen,
        foreground = Screen.colors.White,
        bold = true,
      },
      [101] = { background = Screen.colors.DarkGreen, foreground = Screen.colors.White },
    })
    screen:expect([[
      $        ^ │$                             |
                │                              |*4
      {100:<tch] [-]  }{101:[Scratch] [-]                 }|
      {5:-- TERMINAL --}                           |
    ]])
    -- Cell 5 is on the row.
    cursor('\027[6G', { 1, 6, 6, 3 })
    -- A line of 15 cells takes two rows: cell 18 is on the second row, and cell 25 is on its right
    -- edge. The window keeps the terminal's last row at its bottom, so the first line is above it
    -- (#943).
    cursor('\r\n' .. ('x'):rep(15) .. '\027[19G', { 2, 9, 19, 3 })
    cursor('\027[26G', { 2, 10, 20, 4 })
    -- After a line that fills a row, the cursor is on its last character.
    cursor('\r\n' .. ('y'):rep(10), { 3, 10, 10, 0 })
    -- The columns of 'number' are not on the row.
    command('setlocal number')
    cursor('\027[1;25H', { 1, 10, 6, 3 })
    command('setlocal nonumber')
    -- Without 'wrap', the cursor stays in its cell, and the window scrolls sideways.
    command('setlocal nowrap')
    cursor('\027[1;25H', { 1, 6, 25, 22 })
    -- In Normal mode with 'virtualedit', the cell before the cursor, cell 23, is on the right edge.
    command('setlocal wrap virtualedit=all')
    cursor('\027[1;25H', { 1, 10, 10, 7 })
    feed([[<C-\><C-N>]])
    eq({ 1, 10, 10, 7 }, pos())
    -- In Terminal mode the cursor is drawn after virtual text at the end of the line (#922), and
    -- it is the drawn cursor that stays on the rows: cell 8, after ZZ, is on the right edge.
    command('setlocal virtualedit&')
    feed('i')
    local ns = api.nvim_create_namespace('test')
    api.nvim_buf_set_extmark(0, ns, 0, 2, { virt_text = { { 'ZZ' } }, virt_text_pos = 'inline' })
    cursor('\027[1;9H', { 1, 10, 8, 5 })
    screen:expect([[
      $ ZZ     ^ │$ ZZ                          |
      xxxxxxxxxx│xxxxxxxxxxxxxxx               |
      xxxxx     │yyyyyyyyyy                    |
      yyyyyyyyyy│                              |
                │                              |
      {100:<tch] [-]  }{101:[Scratch] [-]                 }|
      {5:-- TERMINAL --}                           |
    ]])
    cursor('\027[1;7H', { 1, 9, 7, 4 })
    command('setlocal number')
    cursor('\027[1;9H', { 1, 10, 4, 1 })
  end)

  -- The cursor goes to the character that the program's cursor is on, after any inline virtual
  -- text before it, in Terminal mode and, a cell to the left, in Normal mode (#922).
  it('puts the cursor on its character after inline virtual text #922', function()
    local screen = Screen.new(30, 5)
    local chan = api.nvim_open_term(0, {})
    -- U+5B57 takes cells 1 and 2.
    local text = 'a\229\173\151bc'
    api.nvim_chan_send(chan, text)
    retry(nil, nil, function()
      eq({ text }, api.nvim_buf_get_lines(0, 0, 1, true))
    end)
    local ns = api.nvim_create_namespace('test')
    for _, mark in ipairs({ { 0, 'XXXX' }, { 1, 'YY' }, { 6, 'Z' } }) do
      api.nvim_buf_set_extmark(0, ns, 0, mark[1], {
        virt_text = { { mark[2] } },
        virt_text_pos = 'inline',
      })
    end
    feed('i')
    local function cursor(output, pos, row)
      api.nvim_chan_send(chan, output)
      screen:expect({
        grid = ([[
        %s|
                                      |*3
        {5:-- TERMINAL --}                |
      ]]):format(row),
      })
      eq(pos, api.nvim_win_get_cursor(0))
    end
    -- On c, cell 4.
    cursor('\027[5G', { 1, 5 }, 'XXXXaYY字b^cZ                  ')
    -- On the second cell of U+5B57.
    cursor('\027[3G', { 1, 1 }, 'XXXXaYY^字bcZ                  ')
    -- Two cells past the text.
    cursor('\027[8G', { 1, 6 }, 'XXXXaYY字bcZ  ^                ')
    -- In Normal mode, the cell before the program's cursor: from the second cell of U+5B57, its
    -- first cell, so the cursor stays. 'cursorcolumn' is drawn at the cursor, also after output
    -- that leaves the cursor in place.
    api.nvim_chan_send(chan, '\027[3G')
    feed([[<C-\><C-N>]])
    command('setlocal cursorcolumn')
    screen:expect([[
      XXXXaYY^字bcZ                  |
             {21: }                      |*3
                                    |
    ]])
    eq({ 1, 1 }, api.nvim_win_get_cursor(0))
    api.nvim_chan_send(chan, '\027[5GQ\027[3G')
    screen:expect([[
      XXXXaYY^字bQZ                  |
             {21: }                      |*3
                                    |
    ]])
  end)

  -- Leaving Terminal mode refreshes the buffer first, so the cursor goes after output that is
  -- still waiting for the refresh timer (#957).
  it(
    'puts the cursor after output that waits for a refresh when Terminal mode ends #957',
    function()
      exec_lua(function()
        _G.chan = vim.api.nvim_open_term(0, {})
        vim.api.nvim_chan_send(_G.chan, 'first')
      end)
      retry(nil, nil, function()
        eq({ 'first' }, api.nvim_buf_get_lines(0, 0, 1, true))
      end)
      feed('i')
      -- The keys of a mapping run without a refresh between them.
      command(
        [[tnoremap <F2> <Cmd>lua vim.api.nvim_chan_send(_G.chan, '\r\nsecond\r\nthird')<CR><C-\><C-N>]]
      )
      feed('<F2>')
      eq({ 'first', 'second', 'third' }, api.nvim_buf_get_lines(0, 0, 3, true))
      -- The cell before the program's cursor, d.
      eq({ 3, 4 }, api.nvim_win_get_cursor(0))
    end
  )

  -- Output that the buffer-update callbacks of that refresh send reaches the buffer at the next
  -- refresh, as during any refresh (#950). Neovim takes the terminal off the list of terminals
  -- that wait for the refresh timer only after that refresh, which drops the refresh that the
  -- output asks for, so the output doesn't reach the buffer (#957).
  it('keeps output that callbacks send while Terminal mode ends #957', function()
    exec_lua(function()
      _G.chan = vim.api.nvim_open_term(0, {})
      vim.api.nvim_chan_send(_G.chan, 'first')
    end)
    retry(nil, nil, function()
      eq({ 'first' }, api.nvim_buf_get_lines(0, 0, 1, true))
    end)
    exec_lua(function()
      vim.api.nvim_buf_attach(0, false, {
        on_lines = function()
          if _G.armed then
            _G.armed = false
            vim.api.nvim_chan_send(_G.chan, '\r\nnested')
          end
        end,
      })
    end)
    feed('i')
    -- The keys of a mapping run without a refresh between them, so the callback runs in the
    -- refresh when Terminal mode ends.
    command(
      [[tnoremap <F2> <Cmd>lua _G.armed = true; vim.api.nvim_chan_send(_G.chan, '\r\nsecond')<CR><C-\><C-N>]]
    )
    feed('<F2>')
    eq({ 'first', 'second' }, api.nvim_buf_get_lines(0, 0, 2, true))
    eq(false, exec_lua('return _G.armed'))
    retry(nil, nil, function()
      eq({ 'first', 'second', 'nested' }, api.nvim_buf_get_lines(0, 0, 3, true))
    end)
  end)

  -- Leaving Terminal mode refreshes the terminal at the window's size, 24 columns, and the resizes
  -- that follow keep line 1, which has the cursor, at the window's top. Before, a scroll noted in
  -- Terminal mode moved the window down to line 3, below its cursor (#956, #957). Line 1 stays one
  -- line at each width (#971).
  it('keeps a window on its cursor after Terminal mode ends before a resize #956', function()
    tt.setup_screen(0, { testprg('shell-test'), 'INTERACT' })
    command('set splitright')
    -- The pseudo-terminal echoes keys as soon as they arrive, even before shell-test prints its
    -- prompt, so wait for the prompt first.
    retry(nil, nil, function()
      matches('^interact %$', api.nvim_buf_get_lines(0, 0, 1, true)[1])
    end)
    tt.feed_data(('A'):rep(30))
    retry(nil, nil, function()
      eq('interact $ ' .. ('A'):rep(30), api.nvim_buf_get_lines(0, 0, 1, true)[1])
    end)
    local win = api.nvim_get_current_win()
    feed([[<C-\><C-O>:vnew|wincmd p<CR><C-\><C-N><Cmd>only|normal! gg25|<CR>20<C-W>v]])
    -- The program echoes B after the resizes. Line 1 then fills two of the five rows of the
    -- 29-column terminal, so the buffer has four lines; at 50 columns it would have five.
    tt.feed_data('B')
    retry(nil, nil, function()
      eq(
        { 'interact $ ' .. ('A'):rep(30) .. 'B', '', '', '' },
        api.nvim_buf_get_lines(api.nvim_win_get_buf(win), 0, -1, true)
      )
    end)
    eq(1, fn.getwininfo(win)[1].topline)
    eq({ 1, 24 }, api.nvim_win_get_cursor(win))
  end)

  -- The program's colors stay on their cells on each row of a line that it printed over several
  -- rows (#971).
  it('draws the colors of each row of a printed line #971', function()
    local screen = Screen.new(12, 5)
    screen:add_extra_attr_ids({
      [100] = { foreground = tonumber('0xcc6666'), fg_indexed = true },
      [101] = { foreground = tonumber('0x81a2be'), fg_indexed = true },
    })
    local chan = open_term_with_input()
    -- The red run starts at the end of the first row and goes on at the start of the second.
    api.nvim_chan_send(chan, 'abcdefghij\027[31mklmn\027[34mOP\027[0mQR')
    retry(nil, nil, function()
      eq({ 'abcdefghijklmnOPQR' }, api.nvim_buf_get_lines(0, 0, 1, true))
    end)
    screen:expect([[
      ^abcdefghij{100:kl}|
      {100:mn}{101:OP}QR      |
                  |*2
                  |
    ]])
    -- A wider window re-wraps the rows, and each color stays on its characters.
    screen:try_resize(14, 5)
    screen:expect([[
      ^abcdefghij{100:klmn}|
      {101:OP}QR          |
                    |*2
                    |
    ]])
    -- So it does when the line goes into history.
    api.nvim_chan_send(chan, '\r\n1\r\n2\r\n3\r\n4')
    feed('gg')
    screen:expect([[
      ^abcdefghij{100:klmn}|
      {101:OP}QR          |
      1             |
      2             |
                    |
    ]])
  end)

  -- The terminal draws a character that the editor can't print, which takes one cell, as one
  -- highlighted mark, so the text after it stays in the program's columns and a row that fills the
  -- terminal fits its window. Other buffers draw its code (#874).
  it('draws a character that the editor cannot print as one mark #874', function()
    local screen = Screen.new(20, 5)
    local chan = open_term_with_input()
    -- The program puts b in cell 2 and X in cell 9, then fills the next row with U+FFF9 and 19 x.
    local rows = { 'a\239\191\185b      X', '\239\191\185' .. ('x'):rep(19), 'NEXT' }
    api.nvim_chan_send(chan, 'a\239\191\185b\027[10GX\r\n' .. rows[2] .. '\r\nNEXT')
    retry(nil, nil, function()
      eq(rows, api.nvim_buf_get_lines(0, 0, 3, true))
    end)
    screen:expect([[
      ^a{18:?}b      X          |
      {18:?}xxxxxxxxxxxxxxxxxxx|
      NEXT                |
                          |
                          |
    ]])
    -- Scrolling sideways past the end of the cursor's line moves the cursor to the longest line on
    -- the screen, measured with one column for each mark: three marks are shorter than 10 x.
    local marks = ('\239\191\185'):rep(3)
    api.nvim_chan_send(chan, '\027[H\027[2J' .. marks .. '\r\n' .. ('x'):rep(10))
    local first = api.nvim_buf_line_count(0) - 3
    retry(nil, nil, function()
      eq({ marks, ('x'):rep(10) }, api.nvim_buf_get_lines(0, first - 1, first + 1, true))
    end)
    command('setlocal nowrap')
    api.nvim_win_set_cursor(0, { first, 0 })
    api.nvim_input_mouse('wheel', 'right', '', 0, 0, 0)
    poke_eventloop()
    eq(6, fn.winsaveview().leftcol)
    eq(first + 1, fn.line('.'))
    -- A character that the editor can't print and the terminal gives no column, which only an edit
    -- can put in the line, is drawn as its code.
    fn.winrestview({ leftcol = 0 })
    command('setlocal wrap modifiable')
    api.nvim_buf_set_lines(0, first - 1, first, true, { 'a\226\128\139b' })
    screen:expect({ any = 'a{18:<200b>}b' })
    -- strdisplaywidth() measures as the current window draws.
    eq(1, fn.strdisplaywidth('\239\191\185'))
    command('enew')
    api.nvim_buf_set_lines(0, 0, -1, true, { 'a\239\191\185b' })
    screen:expect([[
      ^a{18:<fff9>}b            |
      {1:~                   }|*3
                          |
    ]])
    eq(6, fn.strdisplaywidth('\239\191\185'))
  end)

  it('cuts a row whose text overflows the line buffer #904', function()
    command('set columns=600')
    local function check(cluster, row_cells, cells)
      local buf = exec_lua(function(text)
        local buf = vim.api.nvim_create_buf(true, false)
        vim.api.nvim_open_win(
          buf,
          true,
          { relative = 'editor', row = 0, col = 0, width = 600, height = 5 }
        )
        _G.chan = vim.api.nvim_open_term(buf, {})
        vim.api.nvim_chan_send(_G.chan, text)
        return buf
      end, cluster:rep(row_cells))
      -- The row stops before the cell that starts at or past 0x1fff - 32 bytes.
      local want = cluster:rep(cells)
      retry(nil, 5000, function()
        eq(want, api.nvim_buf_get_lines(buf, 0, 1, true)[1])
      end)
      exec_lua(function()
        vim.api.nvim_chan_send(_G.chan, ('\r\n'):rep(6))
      end)
      retry(nil, 5000, function()
        eq(7, api.nvim_buf_line_count(buf))
        eq(want, api.nvim_buf_get_lines(buf, 0, 1, true)[1])
      end)
      command('bwipeout! ' .. buf)
    end
    -- Written in UTF-8 bytes because PUC Lua 5.1 has no `\u{}` escape. U+20D0 is a combining mark;
    -- one column, 31 bytes each.
    check('e' .. ('\226\131\144'):rep(10), 600, 264)
    -- Two columns, 30 bytes each.
    check('\229\173\151' .. ('\226\131\144'):rep(9), 300, 272)
    assert_alive()
  end)

  -- Waits until the terminal of `_G.chan` has the size of its window, which it takes after a
  -- redraw.
  local function wait_size(width, height)
    local want = ('\27[%d;%dR'):format(height, width)
    retry(nil, 5000, function()
      eq(
        want,
        exec_lua(function()
          _G.reply = nil
          vim.cmd('redraw')
          -- Asks for the bottom right cell's position, keeping the cursor where it is.
          vim.api.nvim_chan_send(_G.chan, '\0277\27[999;999H\27[6n\0278')
          vim.wait(100, function()
            return _G.reply ~= nil
          end)
          return _G.reply
        end)
      )
    end)
  end
  -- Opens a terminal in a `width` x `height` float, as `_G.chan` in `_G.win`.
  local function float_term(width, height)
    local buf = exec_lua(function(w, h)
      local buf = vim.api.nvim_create_buf(true, false)
      _G.win = vim.api.nvim_open_win(
        buf,
        true,
        { relative = 'editor', row = 0, col = 0, width = w, height = h }
      )
      _G.chan = vim.api.nvim_open_term(buf, {
        on_input = function(_, _, _, data)
          _G.reply = data
        end,
      })
      return buf
    end, width, height)
    wait_size(width, height)
    return buf
  end
  local function send(text)
    exec_lua(function(s)
      vim.api.nvim_chan_send(_G.chan, s)
    end, text)
  end
  local function size(width, height)
    exec_lua(function(w, h)
      vim.api.nvim_win_set_config(_G.win, { width = w, height = h })
    end, width, height)
    wait_size(width, height)
  end
  local function lines(buf, want)
    retry(nil, 5000, function()
      eq(want, api.nvim_buf_get_lines(buf, 0, -1, true))
    end)
  end

  it('counts the newest history line again after pops, clears and resets #908', function()
    -- In a debug build, each push checks the kept count against a new one.
    command('set columns=40 lines=20')
    local function term(height)
      return float_term(10, height)
    end
    local x40, x50 = ('x'):rep(40), ('x'):rep(50)

    -- A taller screen takes back the newest row of history, the second row of a wrapped line, and
    -- the next push continues that line.
    local buf = term(3)
    send(x40 .. '\r\na')
    lines(buf, { x40, 'a' })
    size(10, 4)
    send('\r\nb\r\nc')
    lines(buf, { x40, 'a', 'b', 'c' })
    command('bwipeout! ' .. buf)

    -- A lower 'scrollback' drops the oldest lines of history with all their rows. A row that
    -- continues the line before it adds no line (#971).
    buf = term(3)
    send('o1\r\n' .. x50 .. '\r\na\r\nb')
    lines(buf, { 'o1', x50, 'a', 'b' })
    command('setlocal scrollback=1')
    lines(buf, { x50, 'a', 'b' })
    send('\r\nc')
    lines(buf, { x50, 'a', 'b', 'c' })
    send('\r\nd')
    lines(buf, { 'a', 'b', 'c', 'd' })
    command('bwipeout! ' .. buf)

    -- ED 3 and RIS clear history.
    for _, clear in ipairs({ '\27[3J', '\27c' }) do
      buf = term(3)
      send(x50 .. '\r\na\r\nb')
      lines(buf, { x50, 'a', 'b' })
      send(clear .. 'p\r\nq\r\nr\r\ns')
      retry(nil, 5000, function()
        eq('s', api.nvim_buf_get_lines(buf, -2, -1, true)[1])
      end)
      command('bwipeout! ' .. buf)
    end

    -- A width change clears the rows in history of the line that a shell redraws, which become
    -- lines of their own (#765).
    buf = term(3)
    local c = ('c'):rep(10)
    send('o1\r\n\27]133;A;redraw=last\7p$ \27]133;B\7' .. ('c'):rep(46))
    lines(buf, { 'o1', 'p$ ' .. ('c'):rep(46) })
    size(20, 3)
    send('\27]133;C\7\r\n\r\n\r\n\r\nz')
    retry(nil, 5000, function()
      eq('z', api.nvim_buf_get_lines(buf, -2, -1, true)[1])
    end)
    command('bwipeout! ' .. buf)
    assert_alive()
  end)

  -- The buffer keeps the line whole while its rows re-wrap (#971). After each resize, a character
  -- written in the second column of the screen's first row shows where the emulator now breaks
  -- the line's rows, and that the terminal refreshed at the new width.
  it('re-wraps a line that straddles history and the screen #909', function()
    command('set columns=40 lines=20')
    local function x(n)
      return ('x'):rep(n)
    end
    -- History holds `o1` and the line's first row; widening takes that row back and re-wraps the
    -- whole line, so the screen's rows are x20, x5 and ab.
    local buf = float_term(10, 3)
    send('o1\r\n' .. x(25) .. '\r\nab')
    lines(buf, { 'o1', x(25), 'ab' })
    size(20, 3)
    send('\027[1;2HZ')
    lines(buf, { 'o1', 'xZ' .. x(23), 'ab' })
    command('bwipeout! ' .. buf)

    -- Narrowing re-wraps it too, and pushes back the rows that no longer fit: history holds `o1`
    -- and x15, and the screen's rows are x15, x15 and ab.
    buf = float_term(20, 3)
    send('o1\r\n' .. x(45) .. '\r\nab')
    lines(buf, { 'o1', x(45), 'ab' })
    size(15, 3)
    send('\027[1;2HZ')
    lines(buf, { 'o1', x(16) .. 'Z' .. x(28), 'ab' })
    command('bwipeout! ' .. buf)
    assert_alive()
  end)

  -- Each line that the program prints is one buffer line, however many rows it fills, on the
  -- screen and in history, so the cursor, marks, searches, yanks and TermRequest positions see it
  -- whole, as in a file of the output. The alternate screen has a line for each row (#971).
  it('keeps each printed line as one buffer line #971', function()
    command('autocmd! nvim.terminal TermRequest')
    exec_lua(function()
      _G.cursors = {}
      vim.api.nvim_create_autocmd('TermRequest', {
        callback = function(ev)
          table.insert(_G.cursors, ev.data.cursor)
        end,
      })
    end)
    local osc = '\027]133;D\027\\'
    local buf = float_term(10, 3)
    send('abcdefghijKLMNO' .. osc .. '\r\nnext\027[2;3H' .. osc)
    lines(buf, { 'abcdefghijKLMNO', 'next' })
    retry(nil, nil, function()
      eq({ { 1, 15 }, { 1, 12 } }, exec_lua('return _G.cursors'))
    end)
    local ns = api.nvim_create_namespace('test')
    local id = api.nvim_buf_set_extmark(buf, ns, 0, 10, {})
    api.nvim_buf_set_mark(buf, 'a', 1, 11, {})
    -- In Terminal mode the cursor is on the program's cursor, M, on the line's second row.
    feed('i')
    retry(nil, nil, function()
      eq({ 1, 12 }, api.nvim_win_get_cursor(0))
    end)
    feed([[<C-\><C-N>]])
    -- The line goes into history whole, with its marks.
    send('\027[3;1H\r\n1\r\n2\r\n3')
    lines(buf, { 'abcdefghijKLMNO', 'next', '1', '2', '3' })
    eq({ 0, 10 }, api.nvim_buf_get_extmark_by_id(buf, ns, id, {}))
    eq({ 1, 11 }, api.nvim_buf_get_mark(buf, 'a'))
    -- A resize keeps the lines and the marks.
    size(20, 3)
    send('\r\n4')
    lines(buf, { 'abcdefghijKLMNO', 'next', '1', '2', '3', '4' })
    eq({ 0, 10 }, api.nvim_buf_get_extmark_by_id(buf, ns, id, {}))
    eq({ 1, 11 }, api.nvim_buf_get_mark(buf, 'a'))
    size(10, 3)
    send('\r\n5')
    lines(buf, { 'abcdefghijKLMNO', 'next', '1', '2', '3', '4', '5' })
    eq({ 0, 10 }, api.nvim_buf_get_extmark_by_id(buf, ns, id, {}))
    -- A search finds text across its rows, and a yank takes all of it.
    feed('gg/jK<CR>')
    eq({ 1, 9 }, api.nvim_win_get_cursor(0))
    feed('yy')
    eq('abcdefghijKLMNO\n', fn.getreg('"'))
    -- The alternate screen has a line for each row, and leaving it brings back the main screen.
    send('\027[?1049h\027[H' .. ('w'):rep(15))
    lines(buf, { 'abcdefghijKLMNO', 'next', '1', '2', ('w'):rep(10), ('w'):rep(5), '' })
    send('\027[?1049l')
    lines(buf, { 'abcdefghijKLMNO', 'next', '1', '2', '3', '4', '5' })
    command('bwipeout! ' .. buf)
  end)

  -- When the program wraps a line onto the next row, the buffer joins the next row's line to it,
  -- and when the wrap ends, splits it again, moving the marks with their text, as `:join` and a
  -- line break do (#971).
  it('joins and splits lines with their marks as the program wraps them #971', function()
    local buf = float_term(10, 3)
    send('abcdefghij\r\nxyz')
    lines(buf, { 'abcdefghij', 'xyz', '' })
    local ns = api.nvim_create_namespace('test')
    local f = api.nvim_buf_set_extmark(buf, ns, 0, 5, {})
    local y = api.nvim_buf_set_extmark(buf, ns, 1, 1, {})
    api.nvim_buf_set_mark(buf, 'a', 2, 2, {})
    exec_lua(function()
      _G.changes = {}
      vim.api.nvim_buf_attach(0, false, {
        on_lines = function(_, _, _, first, last, new_last)
          table.insert(_G.changes, { first, last, new_last })
        end,
      })
    end)
    -- J in the last column, then K, which wraps onto the next row, over x.
    send('\027[1;10HJK')
    lines(buf, { 'abcdefghiJKyz', '' })
    eq({ { 0, 2, 1 } }, exec_lua('return _G.changes'))
    exec_lua('_G.changes = {}')
    eq({ 0, 5 }, api.nvim_buf_get_extmark_by_id(buf, ns, f, {}))
    eq({ 0, 11 }, api.nvim_buf_get_extmark_by_id(buf, ns, y, {}))
    eq({ 1, 12 }, api.nvim_buf_get_mark(buf, 'a'))
    -- Erasing the end of the first row ends its wrap.
    send('\027[1;10H\027[K')
    lines(buf, { 'abcdefghi', 'Kyz', '' })
    eq({ { 0, 1, 2 } }, exec_lua('return _G.changes'))
    eq({ 0, 5 }, api.nvim_buf_get_extmark_by_id(buf, ns, f, {}))
    eq({ 1, 1 }, api.nvim_buf_get_extmark_by_id(buf, ns, y, {}))
    eq({ 2, 2 }, api.nvim_buf_get_mark(buf, 'a'))
    command('bwipeout! ' .. buf)
  end)

  -- When history drops lines, the terminal deletes them, then reports them once, as Neovim does
  -- (`delete_scrollback_lines()`), so buffer-update callbacks find each mark on its text. Nero
  -- reported each line after it had moved the marks for all of them, so until the last report a
  -- mark was on another line's text (#1040).
  it('reports the lines that history drops once, with the marks on their text #1040', function()
    local buf = float_term(10, 3)
    command('setlocal scrollback=1')
    send('row1\r\nrow2\r\nrow3\r\nrow4')
    lines(buf, { 'row1', 'row2', 'row3', 'row4' })
    local ns = api.nvim_create_namespace('test')
    api.nvim_buf_set_mark(buf, 'a', 4, 0, {})
    local id = api.nvim_buf_set_extmark(buf, ns, 3, 0, {})
    exec_lua(function(b, n, i)
      _G.changes = {}
      vim.api.nvim_buf_attach(b, false, {
        on_lines = function(_, _, _, first, last, new_last)
          local function text(row)
            return vim.api.nvim_buf_get_lines(b, row, row + 1, false)[1] or ''
          end
          local mark = vim.api.nvim_buf_get_mark(b, 'a')[1] - 1
          local extmark = vim.api.nvim_buf_get_extmark_by_id(b, n, i, {})[1]
          table.insert(_G.changes, { first, last, new_last, text(mark), text(extmark) })
        end,
      })
    end, buf, ns, id)
    -- History keeps `row3` and drops `row1` and `row2`, reported once. Then the write reports the
    -- lines from `row3`, which went into history, to `row6`.
    send('\r\nrow5\r\nrow6')
    lines(buf, { 'row3', 'row4', 'row5', 'row6' })
    eq({ { 0, 2, 0, 'row4', 'row4' }, { 0, 2, 4, 'row4', 'row4' } }, exec_lua('return _G.changes'))
    eq({ 2, 0 }, api.nvim_buf_get_mark(buf, 'a'))
    command('bwipeout! ' .. buf)
  end)

  -- A prompt whose command wraps is one line, marked at its start, and the mark stays there as the
  -- line goes into history and through a resize, so `]]` and `[[` go to whole command lines (#971).
  it('keeps the mark of a prompt whose command wraps #971', function()
    local buf = float_term(10, 3)
    local A = '\027]133;A\007'
    local c15, d12 = ('c'):rep(15), ('d'):rep(12)
    send(A .. '$ ' .. c15 .. '\r\nout1\r\n' .. A .. '$ ' .. d12 .. '\r\nout2')
    lines(buf, { '$ ' .. c15, 'out1', '$ ' .. d12, 'out2' })
    local ns = api.nvim_get_namespaces()['nvim.terminal.prompt']
    local function marks()
      return vim.tbl_map(function(mark)
        return { mark[2], mark[3] }
      end, api.nvim_buf_get_extmarks(buf, ns, 0, -1, {}))
    end
    retry(nil, nil, function()
      eq({ { 0, 0 }, { 2, 0 } }, marks())
    end)
    size(20, 3)
    send('\r\nX')
    lines(buf, { '$ ' .. c15, 'out1', '$ ' .. d12, 'out2', 'X' })
    eq({ { 0, 0 }, { 2, 0 } }, marks())
    api.nvim_win_set_cursor(0, { 2, 3 })
    feed(']]')
    eq({ 3, 0 }, api.nvim_win_get_cursor(0))
    feed('[[')
    eq({ 1, 0 }, api.nvim_win_get_cursor(0))
    command('bwipeout! ' .. buf)
  end)

  it('exit emits FileChangedShell #41759', function()
    local path = t.tmpname()
    write_file(path, 'foo\n')
    command('edit ' .. path)
    command('set noautoread') -- Disable 'autoread' to exercise :checktime specifically.
    api.nvim_buf_set_lines(0, 0, -1, true, { 'local change' })
    n.exec('let g:fcs = 0 | autocmd FileChangedShell * let g:fcs = 1')
    write_file(path, 'external change\n')

    -- Terminal in another tab, so returning to the buffer is not what triggers the check.
    command('tabnew')
    fn.jobstart({ testprg('shell-test'), 'EXIT', '0' }, { term = true })
    retry(nil, 10000, function()
      eq(1, api.nvim_get_var('fcs'))
    end)
  end)

  it('can resume suspended PTY process running in fish', function()
    skip(is_os('win'), 'N/A for Windows')
    skip(fn.executable('fish') == 0, 'missing "fish" command')

    local screen = Screen.new(50, 7)
    screen:add_extra_attr_ids({
      Blank = { background = Screen.colors.NvimLightGrey2 },
      [100] = {
        foreground = Screen.colors.NvimDarkGrey2,
        background = Screen.colors.NvimLightGrey2,
      },
      [101] = {
        foreground = Screen.colors.NvimLightGrey4,
        background = Screen.colors.NvimLightGrey2,
      },
      [102] = {
        foreground = Screen.colors.NvimDarkGrey2,
        background = Screen.colors.NvimLightGrey4,
      },
    })
    command('set shell=fish termguicolors')
    command(('terminal %s -u NONE -i NONE'):format(fn.shellescape(nvim_prog)))
    command('startinsert')
    screen:expect([[
      {Blank:^                                                  }|
      {101:~}{Blank:                                                 }|*3
      {102:[No Name]                       0,0-1          All}|
      {Blank:                                                  }|
      {5:-- TERMINAL --}                                    |
    ]])
    feed('<C-Z>')
    screen:expect([[
                                                        |*5
      ^[Process suspended]                               |
      {5:-- TERMINAL --}                                    |
    ]])
    feed('<Space>')
    screen:expect([[
      {Blank:^                                                  }|
      {101:~}{Blank:                                                 }|*3
      {102:[No Name]                       0,0-1          All}|
      {100:                                                  }|
      {5:-- TERMINAL --}                                    |
    ]])
  end)

  it('term_close() use-after-free #4393', function()
    command('terminal yes')
    feed('<Ignore>') -- Add input to separate two RPC requests
    command('bdelete!')
  end)

  it('bounds escape-sequence parameters like Neovim #539', function()
    local screen = Screen.new(40, 6)
    local chan = api.nvim_open_term(0, {})
    -- More than 24 parameters: the sequence is ignored. 33 or more used to abort Nero.
    api.nvim_chan_send(chan, 'A\027[' .. ('0;'):rep(24) .. '1mB\027[0;1mC\027[0m')
    api.nvim_chan_send(chan, '\027[' .. (';'):rep(40) .. 'mD')
    -- Parameters saturate at 65535 instead of wrapping (2^64 + 5 used to mean 5).
    api.nvim_chan_send(chan, '\027[3;18446744073709551621HE')
    -- An oversized OSC number matches no command (2^32 + 2 used to set the title).
    api.nvim_chan_send(chan, '\027]4294967298;wrapped\007')
    screen:expect([[
      ^AB{5:C}D                                    |
                                              |
                                             E|
                                              |*2
                                              |
    ]])
    eq(0, fn.exists('b:term_title'))
    assert_alive()
  end)

  it('starts the escape sequence that cuts off an OSC, DCS or APC string #603', function()
    local screen = Screen.new(40, 8)
    local chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(chan, 'A\027]13\027]1337;s\007B\r\n')
    api.nvim_chan_send(chan, 'C\027]2;abc\027[2CD\r\n')
    api.nvim_chan_send(chan, 'E\027P$qm\027[2CF\r\n')
    api.nvim_chan_send(chan, 'G\027_ab\027[2CH\r\n')
    api.nvim_chan_send(chan, 'I\027Xab\027^cd\027[2CJ\r\n')
    -- The string and the sequence that cuts it off arrive in two writes.
    api.nvim_chan_send(chan, 'K\027]2;abc')
    api.nvim_chan_send(chan, '\027[1mL')
    screen:expect([[
      ^AB                                      |
      C  D                                    |
      E  F                                    |
      G  H                                    |
      I  J                                    |
      K{5:L}                                      |
                                              |*2
    ]])
    assert_alive()
  end)

  describe('TermRequest', function()
    it('emits events #26972', function()
      local term = api.nvim_open_term(0, {})
      local termbuf = api.nvim_get_current_buf()

      -- Test that <abuf> is the terminal buffer, not the current buffer
      command('au TermRequest * let g:termbuf = +expand("<abuf>")')
      command('wincmd p')

      -- cwd will be inserted in a file URI, which cannot contain backs
      local cwd = t.fix_slashes(fn.getcwd())
      local parent = cwd:match('^(.+/)')
      local expected = '\027]7;file://host' .. parent
      api.nvim_chan_send(term, string.format('%s\027\\', expected))
      eq(expected, eval('v:termrequest'))
      eq(termbuf, eval('g:termbuf'))
    end)

    it('emits event if autocommand is created before sequence terminates', function()
      command('autocmd! nvim.terminal TermRequest')
      local term = api.nvim_open_term(0, {})
      api.nvim_chan_send(term, '\027]777;part')

      exec_lua([[
        vim.api.nvim_create_autocmd('TermRequest', {
          callback = function(ev)
            _G.termrequest_sequence = ev.data.sequence
          end,
        })
      ]])
      api.nvim_chan_send(term, 'ial\027\\')

      eq('\027]777;partial', exec_lua('return _G.termrequest_sequence'))
    end)

    it('emits events for APC', function()
      local term = api.nvim_open_term(0, {})

      -- cwd will be inserted in a file URI, which cannot contain backs
      local cwd = t.fix_slashes(fn.getcwd())
      local parent = cwd:match('^(.+/)')
      local expected = '\027_Gfile://host' .. parent
      api.nvim_chan_send(term, string.format('%s\027\\', expected))
      eq(expected, eval('v:termrequest'))
    end)

    -- A handler created while a request arrives gets the whole request, not the part after it
    -- was created joined to the last request a handler got; DCS and APC requests too (#817).
    it('reports a whole request to a handler created while it arrives #817', function()
      command('autocmd! nvim.terminal TermRequest')
      local term = api.nvim_open_term(0, {})
      exec_lua(function()
        _G.requests = {}
        _G.add_handler = function()
          return vim.api.nvim_create_autocmd('TermRequest', {
            callback = function(ev)
              table.insert(_G.requests, ev.data.sequence)
            end,
          })
        end
      end)
      --- Sends `before`, creates a handler, sends `after`, and deletes the handler once it has
      --- reported the request.
      local function send(before, after)
        local count = #exec_lua('return _G.requests')
        if before ~= '' then
          api.nvim_chan_send(term, before)
        end
        local id = exec_lua('return _G.add_handler()')
        api.nvim_chan_send(term, after)
        retry(nil, nil, function()
          eq(count + 1, #exec_lua('return _G.requests'))
        end)
        api.nvim_del_autocmd(id)
      end
      send('', '\027]777;first\027\\')
      send('\027]777;sec', 'ond\027\\')
      send('\027P1zab', 'cd\027\\')
      send('\027_Gpart', 'ial\027\\')
      eq(
        { '\027]777;first', '\027]777;second', '\027P1zabcd', '\027_Gpartial' },
        exec_lua('return _G.requests')
      )
    end)

    it('reports an OSC sequence as the program sent it #540', function()
      command('autocmd! nvim.terminal TermRequest')
      local cases = {
        { '\027]1337;a\007', '\027]1337;a' },
        { '\027]1337;f\027\\', '\027]1337;f' },
        { '\027]0001337;b\007', '\027]0001337;b' },
        { '\027]052;c;?\007', '\027]052;c;?' },
        { '\027]4294967298;c\007', '\027]4294967298;c' },
        { '\027]abc\007', '\027]abc' },
        { '\027];d\007', '\027];d' },
        { '\027]1337\007', '\027]1337' },
        { '\027]12abc;e\007', '\027]12abc;e' },
        -- The command number arrives in three writes.
        { { '\027]00', '13', '37;x\007' }, '\027]001337;x' },
      }
      local term = exec_lua(function()
        _G.sequences = {}
        local term = vim.api.nvim_open_term(0, {})
        vim.api.nvim_create_autocmd('TermRequest', {
          buf = 0,
          callback = function(ev)
            table.insert(_G.sequences, ev.data.sequence)
          end,
        })
        return term
      end)
      local expected = {} --- @type string[]
      for _, case in ipairs(cases) do
        for _, data in ipairs(type(case[1]) == 'table' and case[1] or { case[1] }) do
          api.nvim_chan_send(term, data)
        end
        table.insert(expected, case[2])
      end
      retry(nil, nil, function()
        eq(expected, exec_lua('return _G.sequences'))
      end)
    end)

    it('does not execute controls inside a string, and reports them #606', function()
      command('autocmd! nvim.terminal TermRequest')
      local cases = {
        { '\027]1337;a\rZ\007', '\027]1337;a\rZ' },
        { '\027]1337;a\nb\007', '\027]1337;a\nb' },
        { '\027]1337;a\bb\007', '\027]1337;a\bb' },
        { '\027]13\r37;y\007', '\027]13\r37;y' },
        { '\027]1\0013;y\007', '\027]1\0013;y' },
        { '\027]1\0003;y\007', '\027]1\0003;y' },
        { '\027]1\1273;y\007', '\027]1\1273;y' },
        { '\027]1337;a\000b\127c\001d\007', '\027]1337;a\000b\127c\001d' },
        { '\027_ab\rZ\027\\', '\027_ab\rZ' },
        { '\027P$qm\rZ\027\\', '\027P$qm\rZ' },
        { '\027P$\rq\000m\027\\', '\027P$\rq\000m' },
        -- A control at the end of one write.
        { { '\027]1337;a\r', '\nb\007' }, '\027]1337;a\r\nb' },
      }
      local term = exec_lua(function()
        _G.sequences = {}
        local term = vim.api.nvim_open_term(0, { force_crlf = false })
        vim.api.nvim_create_autocmd('TermRequest', {
          buf = 0,
          callback = function(ev)
            table.insert(_G.sequences, ev.data.sequence)
          end,
        })
        return term
      end)
      local expected = {} --- @type string[]
      local lines = {} --- @type string[]
      for _, case in ipairs(cases) do
        api.nvim_chan_send(term, 'X')
        for _, data in ipairs(type(case[1]) == 'table' and case[1] or { case[1] }) do
          api.nvim_chan_send(term, data)
        end
        api.nvim_chan_send(term, 'Y\r\n')
        table.insert(expected, case[2])
        table.insert(lines, 'XY')
      end
      -- After ESC, a control is executed, as in an escape sequence.
      api.nvim_chan_send(term, 'X\027^a\027\r\027\\Y\r\n')
      table.insert(lines, 'Y')
      -- The title handler still gets the string without the control.
      api.nvim_chan_send(term, '\027]2;ab\rcd\007')
      table.insert(expected, '\027]2;ab\rcd')
      retry(nil, nil, function()
        eq(expected, exec_lua('return _G.sequences'))
        eq('abcd', api.nvim_buf_get_var(0, 'term_title'))
        eq(lines, api.nvim_buf_get_lines(0, 0, #lines, false))
      end)
    end)

    it('ends a string before an ESC that a control follows #623', function()
      command('autocmd! nvim.terminal TermRequest')
      local cases = {
        { 'X\027]2;t\027\r\027\\Y', 'Y', '\027]2;t' },
        { 'X\027]1337;c\027\r\027\\Y', 'Y', '\027]1337;c' },
        { 'X\027_d\027\r\027\\Y', 'Y', '\027_d' },
        { 'X\027P$qm\027\r\027\\Y', 'Y', '\027P$qm' },
        { 'X\027]1337;k\027\000\027\\Y', 'XY', '\027]1337;k' },
        { 'X\027]1337;l\027\127\027\\Y', 'XY', '\027]1337;l' },
        { 'X\027Xab\027\r\027\\Y', 'Y' },
        -- The ESC ends one write.
        { { 'X\027]1337;m\027', '\r\027\\Y' }, 'Y', '\027]1337;m' },
      }
      local term = exec_lua(function()
        _G.input = {}
        _G.sequences = {}
        local term = vim.api.nvim_open_term(0, {
          force_crlf = false,
          on_input = function(_, _, _, data)
            table.insert(_G.input, data)
          end,
        })
        vim.api.nvim_create_autocmd('TermRequest', {
          buf = 0,
          callback = function(ev)
            table.insert(_G.sequences, ev.data.sequence)
          end,
        })
        return term
      end)
      local expected = {} --- @type string[]
      local lines = {} --- @type string[]
      for _, case in ipairs(cases) do
        for _, data in ipairs(type(case[1]) == 'table' and case[1] or { case[1] }) do
          api.nvim_chan_send(term, data)
        end
        api.nvim_chan_send(term, '\r\n')
        table.insert(lines, case[2])
        if case[3] then
          table.insert(expected, case[3])
        end
      end
      retry(nil, nil, function()
        eq(expected, exec_lua('return _G.sequences'))
        eq('t', api.nvim_buf_get_var(0, 'term_title'))
        -- DECRQSS gets `m` without the ESC.
        eq('\027P1$r0m\027\\', table.concat(exec_lua('return _G.input')))
        eq(lines, api.nvim_buf_get_lines(0, 0, #lines, false))
      end)
    end)

    it('ends only an OSC string at BEL #621', function()
      command('autocmd! nvim.terminal TermRequest')
      local st, bel = '\027\\', '\007'
      local cases = {
        { 'X\027P1zab\007Y\027\\Z', 'XZ', { '\027P1zab\007Y', st } },
        { 'X\027_Gab\007Y\027\\Z', 'XZ', { '\027_Gab\007Y', st } },
        { 'X\027^ab\007Y\027\\Z', 'XZ' },
        { 'X\027Xab\007Y\027\\Z', 'XZ' },
        { 'X\027]1337;ab\007Y', 'XY', { '\027]1337;ab', bel } },
        -- DECRQSS isn't answered at BEL: its data goes on to ST.
        { { 'X\027P$qm\007', 'Y\027\\Z' }, 'XZ', { '\027P$qm\007Y', st } },
      }
      local term = exec_lua(function()
        _G.input = {}
        _G.requests = {}
        local term = vim.api.nvim_open_term(0, {
          force_crlf = false,
          on_input = function(_, _, _, data)
            table.insert(_G.input, data)
          end,
        })
        vim.api.nvim_create_autocmd('TermRequest', {
          buf = 0,
          callback = function(ev)
            table.insert(_G.requests, { ev.data.sequence, ev.data.terminator })
          end,
        })
        return term
      end)
      local expected = {} --- @type string[][]
      local lines = {} --- @type string[]
      for _, case in ipairs(cases) do
        for _, data in ipairs(type(case[1]) == 'table' and case[1] or { case[1] }) do
          api.nvim_chan_send(term, data)
        end
        api.nvim_chan_send(term, '\r\n')
        table.insert(lines, case[2])
        if case[3] then
          table.insert(expected, case[3])
        end
      end
      retry(nil, nil, function()
        eq(expected, exec_lua('return _G.requests'))
        eq('\027P0$r\027\\', table.concat(exec_lua('return _G.input')))
        eq(lines, api.nvim_buf_get_lines(0, 0, #lines, false))
      end)
    end)

    it('runs no OSC command whose number is followed by a byte other than ; #627', function()
      command('autocmd! nvim.terminal TermRequest')
      local cases = {
        { '\027]2x;title\007' },
        { '\027]2 ;title\007' },
        { '\027]2title\027\\' },
        { '\027]0x;title\007' },
        { '\027]2\195\169;title\007' },
        { '\027]2', 'x;title\007' },
      }
      local term = exec_lua(function()
        _G.requests = {}
        local term = vim.api.nvim_open_term(0, { force_crlf = false })
        vim.api.nvim_create_autocmd('TermRequest', {
          buf = 0,
          callback = function(ev)
            table.insert(_G.requests, ev.data.sequence)
          end,
        })
        return term
      end)
      api.nvim_chan_send(term, '\027]2;before\007')
      local expected = { '\027]2;before' } --- @type string[]
      for _, parts in ipairs(cases) do
        for _, data in ipairs(parts) do
          api.nvim_chan_send(term, data)
        end
        local sent = table.concat(parts)
        table.insert(expected, (sent:gsub('\027\\$', ''):gsub('\007$', '')))
      end
      api.nvim_chan_send(term, 'X')
      retry(nil, nil, function()
        eq(expected, exec_lua('return _G.requests'))
        eq('before', api.nvim_buf_get_var(0, 'term_title'))
        eq({ 'X' }, api.nvim_buf_get_lines(0, 0, 1, false))
      end)
    end)

    it('passes DEL to OSC handlers and controls to DCS handlers #620', function()
      command('autocmd! nvim.terminal TermRequest')
      local term = exec_lua(function()
        _G.input = {}
        return vim.api.nvim_open_term(0, {
          on_input = function(_, _, _, data)
            table.insert(_G.input, data)
          end,
        })
      end)
      -- DEL is part of a title, and a command number with DEL in it runs no command.
      api.nvim_chan_send(term, '\027]2;ab\127cd\007\027]\1272;title\007\027]2\127;title\007')
      -- C0 controls in the data of a DECRQSS request make it invalid. DEL is still dropped, and
      -- so are controls in the part before the data.
      local requests = {
        { '\027P$q\rm\027\\', '\027P0$r\027\\' },
        { '\027P$q\000m\027\\', '\027P0$r\027\\' },
        { '\027P$q\001m\027\\', '\027P0$r\027\\' },
        { '\027P$q\tm\027\\', '\027P0$r\027\\' },
        { '\027P$qm\r\027\\', '\027P0$r\027\\' },
        { '\027P$q\127m\027\\', '\027P1$r0m\027\\' },
        { '\027P$\rqm\027\\', '\027P1$r0m\027\\' },
      }
      local expected = {} --- @type string[]
      for _, request in ipairs(requests) do
        api.nvim_chan_send(term, request[1])
        table.insert(expected, request[2])
      end
      retry(nil, nil, function()
        eq(table.concat(expected), table.concat(exec_lua('return _G.input')))
        eq('ab\127cd', api.nvim_buf_get_var(0, 'term_title'))
      end)
    end)

    -- Neovim reports a string that ESC cuts off, with an ST terminator it didn't receive, and
    -- applies it. Nero discards it, as xterm does: `:help TermRequest` gives the received
    -- terminator, and the handlers of an incomplete string can't know what more was meant,
    -- such as the rest of a URL or of OSC 52 data (#617).
    it('discards a string that ESC cuts off #617', function()
      command('autocmd! nvim.terminal TermRequest')
      local term = exec_lua(function()
        _G.input = {}
        _G.requests = {}
        local term = vim.api.nvim_open_term(0, {
          on_input = function(_, _, _, data)
            table.insert(_G.input, data)
          end,
        })
        vim.api.nvim_create_autocmd('TermRequest', {
          buf = 0,
          callback = function(ev)
            table.insert(_G.requests, { ev.data.sequence, ev.data.terminator })
          end,
        })
        return term
      end)
      api.nvim_chan_send(term, 'X\027]13\027]1337;s\007Y\r\n')
      api.nvim_chan_send(term, 'X\027]2;abc\027[2CY\r\n')
      api.nvim_chan_send(term, 'X\027P$qm\027[2CY\r\n')
      api.nvim_chan_send(term, 'X\027_ab\027[2CY\r\n')
      api.nvim_chan_send(term, 'X\027]8;;https://exam\027[2CY\r\n')
      -- Complete strings after the cases show that the cases have been handled.
      api.nvim_chan_send(term, '\027]1337;end\007\027P$qm\027\\Z')
      retry(nil, nil, function()
        eq({
          { '\027]1337;s', '\007' },
          { '\027]1337;end', '\007' },
          { '\027P$qm', '\027\\' },
        }, exec_lua('return _G.requests'))
        eq('\027P1$r0m\027\\', table.concat(exec_lua('return _G.input')))
        eq({ 'XY', 'X  Y', 'X  Y', 'X  Y', 'X  Y', 'Z' }, api.nvim_buf_get_lines(0, 0, 6, false))
        eq(0, fn.exists('b:term_title'))
      end)
    end)

    -- Neovim ends the string at the ESC, as it does any string that ESC cuts off, then rings
    -- the bell, and the byte after BEL ends an escape sequence. Nero discards cut-off strings
    -- (#617), so it ends the string at ESC BEL as xterm does.
    it('ends an OSC string at ESC BEL, as xterm does #626', function()
      local screen = Screen.new(50, 7)
      command('set belloff=')
      command('autocmd! nvim.terminal TermRequest')
      local term = exec_lua(function()
        _G.requests = {}
        local term = vim.api.nvim_open_term(0, {})
        vim.api.nvim_create_autocmd('TermRequest', {
          buf = 0,
          callback = function(ev)
            table.insert(_G.requests, { ev.data.sequence, ev.data.terminator })
          end,
        })
        return term
      end)
      api.nvim_chan_send(term, 'X\027]2;ab\027\007Y\r\n')
      api.nvim_chan_send(term, 'X\027]2;cd\027\007\027\\Y\r\n')
      api.nvim_chan_send(term, 'X\027]1337;ef\027\007Y')
      local line = 'XY' .. (' '):rep(48) .. '|'
      screen:expect({
        grid = table.concat({ '^' .. line, line, line, (' '):rep(50) .. '|*4' }, '\n'),
        condition = function()
          eq(false, screen.bell)
        end,
      })
      retry(nil, nil, function()
        eq({
          { '\027]2;ab', '\007' },
          { '\027]2;cd', '\007' },
          { '\027]1337;ef', '\007' },
        }, exec_lua('return _G.requests'))
        eq('cd', api.nvim_buf_get_var(0, 'term_title'))
      end)
    end)

    it('reports DECRQSS, which the terminal also answers #604', function()
      command('autocmd! nvim.terminal TermRequest')
      local term = exec_lua(function()
        _G.input = {}
        _G.requests = {}
        local term = vim.api.nvim_open_term(0, {
          on_input = function(_, _, _, data)
            table.insert(_G.input, data)
          end,
        })
        vim.api.nvim_create_autocmd('TermRequest', {
          buf = 0,
          callback = function(ev)
            table.insert(_G.requests, { ev.data.sequence, ev.data.terminator })
          end,
        })
        return term
      end)
      api.nvim_chan_send(term, '\027P$qr\027\\')
      -- The request arrives in two writes.
      api.nvim_chan_send(term, '\027P$q')
      api.nvim_chan_send(term, 'r\027\\')
      local reply = ('\027P1$r1;%dr\027\\'):format(api.nvim_win_get_height(0))
      retry(nil, nil, function()
        eq({ { '\027P$qr', '\027\\' }, { '\027P$qr', '\027\\' } }, exec_lua('return _G.requests'))
        eq(reply .. reply, table.concat(exec_lua('return _G.input')))
      end)
    end)

    it('reports a DCS command longer than 16 bytes as the program sent it #619', function()
      command('autocmd! nvim.terminal TermRequest')
      local cases = {
        { '\027P1;2;3;4;5;6;77q#0\027\\', '\027P1;2;3;4;5;6;77q#0' },
        { '\027P1;2;3;4;5;6;7;8;9;10;11;12q#0\027\\', '\027P1;2;3;4;5;6;7;8;9;10;11;12q#0' },
        -- The command arrives in two writes.
        {
          { '\027P1;2;3;4;5;6;7;8;9', ';10;11;12q#1\027\\' },
          '\027P1;2;3;4;5;6;7;8;9;10;11;12q#1',
        },
      }
      local term = exec_lua(function()
        _G.sequences = {}
        local term = vim.api.nvim_open_term(0, {})
        vim.api.nvim_create_autocmd('TermRequest', {
          buf = 0,
          callback = function(ev)
            table.insert(_G.sequences, ev.data.sequence)
          end,
        })
        return term
      end)
      local expected = {} --- @type string[]
      for _, case in ipairs(cases) do
        for _, data in ipairs(type(case[1]) == 'table' and case[1] or { case[1] }) do
          api.nvim_chan_send(term, data)
        end
        table.insert(expected, case[2])
      end
      retry(nil, nil, function()
        eq(expected, exec_lua('return _G.sequences'))
      end)
    end)

    it('synchronization #27572', function()
      command('autocmd! nvim.terminal TermRequest')
      local term = exec_lua([[
        _G.input = {}
        local term = vim.api.nvim_open_term(0, {
          on_input = function(_, _, _, data)
            table.insert(_G.input, data)
          end,
          force_crlf = false,
        })
        vim.api.nvim_create_autocmd('TermRequest', {
          callback = function(ev)
            if ev.data.sequence == '\027]777;?' then
              table.insert(_G.input, '\027]777;ok\027\\')
            end
          end
        })
        return term
      ]])
      api.nvim_chan_send(term, '\027]777;?\007\027[5n\027]777;?\007\027[5n')
      eq({
        '\027]777;ok\027\\',
        '\027[0n',
        '\027]777;ok\027\\',
        '\027[0n',
      }, exec_lua('return _G.input'))
    end)

    it('works with vim.wait() from another autocommand #32706', function()
      command('autocmd! nvim.terminal TermRequest')
      exec_lua([[
        local term = vim.api.nvim_open_term(0, {})
        vim.api.nvim_create_autocmd('TermRequest', {
          buf = 0,
          callback = function(ev)
            _G.sequence = ev.data.sequence
            _G.v_termrequest = vim.v.termrequest
          end,
        })
        vim.api.nvim_create_autocmd('TermEnter', {
          buf = 0,
          callback = function()
            vim.api.nvim_chan_send(term, '\027]11;?\027\\')
            _G.result = vim.wait(3000, function()
              local expected = '\027]11;?'
              return _G.sequence == expected and _G.v_termrequest == expected
            end)
          end,
        })
      ]])
      feed('i')
      retry(nil, 4000, function()
        eq(true, exec_lua('return _G.result'))
      end)
    end)

    it('includes pending scrollback in cursor position', function()
      command('autocmd! nvim.terminal TermRequest')
      local screen = Screen.new(50, 10)
      local term = exec_lua([[
        _G.cursor = {}
        local term = vim.api.nvim_open_term(0, {})
        vim.api.nvim_create_autocmd('TermRequest', {
          callback = function(ev)
            _G.cursor = ev.data.cursor
          end
        })
        return term
      ]])
      feed('a')

      api.nvim_chan_send(term, string.rep('>\n', 9) .. '\027]133;D\027\\')
      screen:expect([[
        >                                                 |*8
        ^                                                  |
        {5:-- TERMINAL --}                                    |
      ]])
      eq({ 10, 0 }, exec_lua('return _G.cursor'))

      local function expect_cursor_line(text)
        retry(nil, nil, function()
          local row = exec_lua('return _G.cursor[1]')
          eq(text, api.nvim_buf_get_lines(0, row - 1, row, true)[1])
        end)
      end
      -- Rows that history dropped before the request don't shift the cursor line.
      api.nvim_set_option_value('scrollback', 10, {})
      api.nvim_chan_send(term, string.rep('>\n', 5000) .. 'pruned\027]133;D\027\\')
      expect_cursor_line('pruned')
      -- The alternate screen is below the primary scrollback.
      api.nvim_chan_send(term, '\027[?1049h\027[2;1Halt\027]133;D\027\\')
      expect_cursor_line('alt')
    end)

    it('includes cursor position #31609', function()
      command('autocmd! nvim.terminal TermRequest')
      local screen = Screen.new(50, 10)
      local term = exec_lua([[
        _G.cursor = {}
        local term = vim.api.nvim_open_term(0, {})
        vim.api.nvim_create_autocmd('TermRequest', {
          callback = function(ev)
            _G.cursor = ev.data.cursor
          end
        })
        return term
      ]])
      -- Enter terminal mode so that the cursor follows the output
      feed('a')

      -- Put some lines into the scrollback. This tests the conversion from terminal line to buffer
      -- line.
      api.nvim_chan_send(term, string.rep('>\n', 20))
      screen:expect([[
        >                                                 |*8
        ^                                                  |
        {5:-- TERMINAL --}                                    |
      ]])

      -- Emit an OSC escape sequence
      api.nvim_chan_send(term, 'Hello\nworld!\027]133;D\027\\')
      screen:expect([[
        >                                                 |*7
        Hello                                             |
        world!^                                            |
        {5:-- TERMINAL --}                                    |
      ]])
      eq({ 22, 6 }, exec_lua('return _G.cursor'))

      api.nvim_chan_send(term, '\nHello\027]133;D\027\\\nworld!\n')
      screen:expect([[
        >                                                 |*4
        Hello                                             |
        world!                                            |
        Hello                                             |
        world!                                            |
        ^                                                  |
        {5:-- TERMINAL --}                                    |
      ]])
      eq({ 23, 5 }, exec_lua('return _G.cursor'))

      api.nvim_chan_send(term, 'Hello\027]133;D\027\\\nworld!' .. ('\n'):rep(6))
      screen:expect([[
        world!                                            |
        Hello                                             |
        world!                                            |
                                                          |*5
        ^                                                  |
        {5:-- TERMINAL --}                                    |
      ]])
      eq({ 25, 5 }, exec_lua('return _G.cursor'))

      api.nvim_set_option_value('scrollback', 10, {})
      eq(19, api.nvim_buf_line_count(0))

      api.nvim_chan_send(term, 'Hello\nworld!\027]133;D\027\\')
      screen:expect([[
        Hello                                             |
        world!                                            |
                                                          |*5
        Hello                                             |
        world!^                                            |
        {5:-- TERMINAL --}                                    |
      ]])
      eq({ 19, 6 }, exec_lua('return _G.cursor'))

      api.nvim_chan_send(term, '\nHello\027]133;D\027\\\nworld!\n')
      screen:expect([[
                                                          |*4
        Hello                                             |
        world!                                            |
        Hello                                             |
        world!                                            |
        ^                                                  |
        {5:-- TERMINAL --}                                    |
      ]])
      eq({ 17, 5 }, exec_lua('return _G.cursor'))

      api.nvim_chan_send(term, 'Hello\027]133;D\027\\\nworld!' .. ('\n'):rep(6))
      screen:expect([[
        world!                                            |
        Hello                                             |
        world!                                            |
                                                          |*5
        ^                                                  |
        {5:-- TERMINAL --}                                    |
      ]])
      eq({ 12, 5 }, exec_lua('return _G.cursor'))

      api.nvim_chan_send(term, 'Hello\027]133;D\027\\\nworld!' .. ('\n'):rep(8))
      screen:expect([[
        world!                                            |
                                                          |*7
        ^                                                  |
        {5:-- TERMINAL --}                                    |
      ]])
      eq({ 10, 5 }, exec_lua('return _G.cursor'))

      api.nvim_chan_send(term, 'Hello\027]133;D\027\\\nworld!' .. ('\n'):rep(20))
      screen:expect([[
                                                          |*8
        ^                                                  |
        {5:-- TERMINAL --}                                    |
      ]])
      eq({ -2, 5 }, exec_lua('return _G.cursor'))
    end)

    it('gives the cursor column in bytes #916', function()
      command('autocmd! nvim.terminal TermRequest')
      command('set columns=3000')
      local term = exec_lua([[
        _G.cursors = {}
        local term = vim.api.nvim_open_term(0, {})
        vim.api.nvim_create_autocmd('TermRequest', {
          callback = function(ev)
            table.insert(_G.cursors, ev.data.cursor)
          end
        })
        return term
      ]])
      local osc = '\027]133;D\027\\'
      -- 'e' and U+0301 share a cell; U+5B57 takes two.
      local text = 'a\195\188\195\188\229\173\151be\204\129'
      local function cursors(output, count)
        exec_lua('_G.cursors = {}')
        api.nvim_chan_send(term, output)
        retry(nil, nil, function()
          eq(count, exec_lua('return #_G.cursors'))
        end)
        return exec_lua('return _G.cursors')
      end
      eq({
        -- After the text: 7 cells, 12 bytes.
        { 1, 12 },
        -- On the second cell of U+5B57: its first byte.
        { 1, 5 },
        -- Two cells past the text: 12 bytes and 2 cells.
        { 1, 14 },
      }, cursors(text .. osc .. '\r\027[4C' .. osc .. '\r\027[9C' .. osc, 3))
      retry(nil, nil, function()
        eq({ text, '' }, api.nvim_buf_get_lines(0, 0, 2, true))
      end)
      -- A row that moves into history before the request is handled. Erased cells count a byte each.
      eq({ { 2, 6 } }, cursors('\r\n\229\173\151\027[2Cz' .. osc .. ('\r\n'):rep(30), 1))
      retry(nil, nil, function()
        eq('\229\173\151  z', api.nvim_buf_get_lines(0, 1, 2, true)[1])
      end)
      -- On the second cell of the second U+5B57 of a row in history.
      local wide = '\195\188\229\173\151\229\173\151'
      eq({ { 32, 5 } }, cursors(wide .. '\r\027[4C' .. osc .. ('\r\n'):rep(30), 1))
      retry(nil, nil, function()
        eq(wide, api.nvim_buf_get_lines(0, 31, 32, true)[1])
      end)
      -- Past the text that the line keeps: 2720 cells of 3 bytes, then 80 cells.
      local long = ('e\204\129'):rep(2800)
      eq({ { 62, 8240 } }, cursors(long .. osc, 1))
      retry(nil, nil, function()
        eq(long:sub(1, 8160), api.nvim_buf_get_lines(0, 61, 62, true)[1])
      end)
    end)

    it('gives a byte of a line that the user changed #931', function()
      command('autocmd! nvim.terminal TermRequest')
      local term = exec_lua([[
        _G.cursors = {}
        local term = vim.api.nvim_open_term(0, {})
        vim.api.nvim_create_autocmd('TermRequest', {
          callback = function(ev)
            table.insert(_G.cursors, ev.data.cursor)
            -- Changes the line before the next request on it is handled.
            if ev.data.sequence:find('change', 1, true) then
              local lnum = ev.data.cursor[1]
              vim.api.nvim_buf_set_lines(ev.buf, lnum - 1, lnum, true, { 'XY\229\173\151Z' })
            end
            -- Switches to 132 columns (DECCOLM), a resize that waits for the next refresh.
            if ev.data.sequence:find('deccolm', 1, true) then
              vim.api.nvim_chan_send(term, '\027[?40h\027[?3h')
            end
          end
        })
        return term
      ]])
      local osc = '\027]133;D\027\\'
      local wide = '\229\173\151'
      local changed = 'XY' .. wide .. 'Z'
      local function cursors(output, count)
        exec_lua('_G.cursors = {}')
        api.nvim_chan_send(term, output)
        retry(nil, nil, function()
          eq(count, exec_lua('return #_G.cursors'))
        end)
        return exec_lua('return _G.cursors')
      end
      local function line_becomes(lnum, text)
        retry(nil, nil, function()
          eq({ text }, api.nvim_buf_get_lines(0, lnum - 1, lnum, true))
        end)
      end
      api.nvim_chan_send(term, 'a' .. wide .. 'b')
      line_becomes(1, 'a' .. wide .. 'b')
      api.nvim_set_option_value('modifiable', true, { buf = 0 })
      api.nvim_buf_set_lines(0, 0, 1, true, { changed })
      -- Output on another row, refreshed after the change.
      api.nvim_chan_send(term, '\r\nzz')
      line_becomes(2, 'zz')
      -- Cell 3 is the second cell of U+5B57 in the changed line, counting its cells as the terminal
      -- does: its first byte, where the cursor goes, not b, the character in the row's cell 3.
      eq({ { 1, 2 } }, cursors('\027[1;4H' .. osc, 1))
      feed('i')
      eq({ 1, 2 }, api.nvim_win_get_cursor(0))
      feed([[<C-\><C-N>]])
      -- The refresh before the request is handled writes the output that comes with it, which
      -- rewrites the row, so the row gives the byte: a blank cell after U+5B57.
      eq({ { 1, 3 } }, cursors('\r' .. wide .. osc, 1))
      line_becomes(1, wide .. ' b')
      -- During a synchronized update the request is handled without a refresh, and the end of the
      -- update rewrites every row, so the row gives the byte: b.
      api.nvim_buf_set_lines(0, 0, 1, true, { changed })
      eq({ { 1, 4 } }, cursors('\027[?2026h\r\027[3C' .. osc, 1))
      eq({ changed }, api.nvim_buf_get_lines(0, 0, 1, true))
      api.nvim_chan_send(term, '\027[?2026l')
      line_becomes(1, wide .. ' b')
      -- So does the refresh after a resize.
      api.nvim_buf_set_lines(0, 0, 1, true, { changed })
      exec_lua(function(chan, output)
        _G.cursors = {}
        vim.api.nvim_chan_send(chan, output)
        vim.o.columns = 70
      end, term, '\r\027[3C' .. osc)
      retry(nil, nil, function()
        eq({ { 1, 4 } }, exec_lua('return _G.cursors'))
      end)
      line_becomes(1, wide .. ' b')
      -- A line in history that the first request's handler changes before the second is handled.
      eq(
        { { 2, 5 }, { 2, 2 } },
        cursors('\r\na' .. wide .. 'b\027]1337;change\027\\\r\027[3C' .. osc .. ('\r\n'):rep(30), 2)
      )
      eq({ changed }, api.nvim_buf_get_lines(0, 1, 2, true))
      -- After the program cleared history (CSI 3 J), which the refresh deletes above the lines that
      -- the requests name: a changed line and one that isn't.
      api.nvim_chan_send(term, '\r\na' .. wide .. 'b\r\na' .. wide .. 'b')
      retry(nil, nil, function()
        eq({ 'a' .. wide .. 'b', 'a' .. wide .. 'b' }, api.nvim_buf_get_lines(0, -3, -1, true))
      end)
      api.nvim_buf_set_lines(0, -3, -2, true, { changed })
      local both = cursors('\027[A\r\027[3C' .. osc .. '\027[B\r\027[3C' .. osc .. '\027[3J', 2)
      local last = both[2][1]
      eq({ { last - 1, 2 }, { last, 4 } }, both)
      retry(nil, nil, function()
        eq(last, api.nvim_buf_line_count(0))
        eq({ changed, 'a' .. wide .. 'b' }, api.nvim_buf_get_lines(0, -3, -1, true))
      end)
      -- A changed line in history after 132-column mode resizes the terminal, which the refresh
      -- before the second request is handled writes into the buffer, keeping the line.
      both = cursors(
        '\r\na' .. wide .. 'b\027]1337;change;deccolm\027\\\r\027[3C' .. osc .. ('\r\n'):rep(30),
        2
      )
      local lnum = both[1][1]
      eq({ { lnum, 5 }, { lnum, 2 } }, both)
      local long = ('x'):rep(100)
      api.nvim_chan_send(term, long)
      retry(nil, nil, function()
        eq({ changed }, api.nvim_buf_get_lines(0, lnum - 1, lnum, true))
        eq(true, vim.tbl_contains(api.nvim_buf_get_lines(0, 0, -1, true), long))
      end)
    end)

    it('refreshes the buffer before handlers run #964', function()
      command('autocmd! nvim.terminal TermRequest')
      local term = exec_lua(function()
        _G.seen = {}
        local term = vim.api.nvim_open_term(0, {})
        vim.api.nvim_create_autocmd('TermRequest', {
          callback = function(ev)
            local row = ev.data.cursor[1]
            table.insert(_G.seen, {
              ev.data.cursor,
              vim.api.nvim_buf_get_lines(ev.buf, row - 1, row, true)[1],
            })
          end,
        })
        return term
      end)
      local function seen(output, count)
        exec_lua('_G.seen = {}')
        api.nvim_chan_send(term, output)
        retry(nil, nil, function()
          eq(count, exec_lua('return #_G.seen'))
        end)
        return exec_lua('return _G.seen')
      end
      -- The handler sees the output written so far: before the request and after it.
      eq({ { { 2, 2 }, '$ ls' } }, seen('abc\r\n$ \027]133;B\007ls', 1))
      -- During a synchronized update (mode 2026) the buffer shows the last frame until the update
      -- ends, and so does the handler.
      eq({ { { 3, 2 }, '' } }, seen('\r\n\027[?2026h$ \027]133;B\007ls', 1))
      eq({ '$ ls', '' }, api.nvim_buf_get_lines(0, 1, 3, true))
      api.nvim_chan_send(term, '\027[?2026l')
      retry(nil, nil, function()
        eq({ '$ ls', '$ ls' }, api.nvim_buf_get_lines(0, 1, 3, true))
      end)
      -- A request during an update waits for its end while rows wait to go into history, so that
      -- its line is in the buffer.
      eq(
        0,
        exec_lua(function(chan)
          _G.seen = {}
          vim.api.nvim_chan_send(chan, '\027[?2026h' .. ('\r\n'):rep(30) .. 'end\027]133;B\007')
          -- Runs after the request's event.
          local handled = false
          vim.schedule(function()
            handled = true
          end)
          vim.wait(10000, function()
            return handled
          end)
          return #_G.seen
        end, term)
      )
      eq({ { { 33, 3 }, 'end' } }, seen('\027[?2026l', 1))
    end)

    -- A buffer-update callback of the refresh can handle a later request of the same output, as
    -- vim.wait() does. Its handlers run at once, during the write, as Neovim's do: the terminal
    -- writes all its lines before it reports them, so the request's line is in the buffer, also
    -- when rows went into history (#971).
    it('runs a request that a callback of the refresh handles #964', function()
      local rows = {}
      for i = 1, 40 do
        rows[i] = ('row%d'):format(i)
      end
      for _, case in ipairs({
        { 'a\027]133;A\007b\r\nc\027]133;A\007d', { { 4, 0 }, { 2, 0 } } },
        {
          '\027]133;A\007' .. table.concat(rows, '\r\n') .. '\027]133;A\007$ ',
          { { 41, 0 }, { 1, 0 } },
          { '$ ', 'row1' },
        },
      }) do
        clear()
        command('autocmd! nvim.terminal TermRequest')
        local seen = exec_lua(function(output)
          local seen = {}
          local term = vim.api.nvim_open_term(0, {})
          vim.api.nvim_create_autocmd('TermRequest', {
            callback = function(ev)
              local row = ev.data.cursor[1]
              local line = vim.api.nvim_buf_get_lines(ev.buf, row - 1, row, false)[1]
              table.insert(seen, { ev.data.cursor, line })
            end,
          })
          local waited = false
          vim.api.nvim_buf_attach(0, false, {
            on_lines = function()
              if not waited then
                waited = true
                vim.wait(0)
              end
            end,
          })
          vim.api.nvim_chan_send(term, output)
          vim.wait(10000, function()
            return #seen == 2
          end)
          return seen
        end, case[1])
        eq(
          case[2],
          vim.tbl_map(function(s)
            return s[1]
          end, seen),
          case[1]
        )
        if case[3] then
          eq(
            case[3],
            vim.tbl_map(function(s)
              return s[2]
            end, seen),
            case[1]
          )
        end
      end
    end)

    -- A callback that runs while autocommands are blocked, as in the refreshes that close a
    -- terminal or run from the refresh timer, can handle a request (vim.wait()). Its handlers run
    -- once autocommands are unblocked, as TermResponse's do, on the buffer that the refresh wrote,
    -- and the requests handled after it wait behind it. Neovim runs no handlers for it (#967).
    describe('handled while autocommands are blocked #967', function()
      before_each(function()
        command('autocmd! nvim.terminal TermRequest')
        exec_lua(function()
          _G.seen = {}
          function _G.open()
            local term = { input = {} }
            term.buf = vim.api.nvim_create_buf(false, true)
            term.chan = vim.api.nvim_open_term(term.buf, {
              on_input = function(_, _, _, data)
                table.insert(term.input, data)
              end,
            })
            return term
          end
          vim.api.nvim_create_autocmd('TermRequest', {
            callback = function(ev)
              local row = ev.data.cursor[1]
              local line = vim.api.nvim_buf_get_lines(ev.buf, row - 1, row, true)[1]
              table.insert(_G.seen, { ev.data.cursor, line })
            end,
          })
          -- Runs `f` in the first buffer-update callback of `term`'s refreshes.
          function _G.on_first_lines(term, f)
            local called = false
            vim.api.nvim_buf_attach(term.buf, false, {
              on_lines = function()
                if not called then
                  called = true
                  f()
                end
              end,
            })
          end
        end)
      end)

      it('runs its handlers when the refresh ends', function()
        local seen = exec_lua(function()
          local term = _G.open()
          _G.on_first_lines(term, function()
            vim.wait(0)
          end)
          vim.api.nvim_chan_send(term.chan, 'a\027]133;A\007b')
          vim.fn.chanclose(term.chan)
          vim.wait(10000, function()
            return #_G.seen > 0
          end)
          return _G.seen
        end)
        eq({ { { 2, 0 }, 'b' } }, seen)
      end)

      it('runs the requests in order', function()
        local res = exec_lua(function()
          local t1, t2 = _G.open(), _G.open()
          _G.on_first_lines(t2, function()
            vim.api.nvim_chan_send(t1.chan, 'R1\027]133;A\007\027[6n')
            vim.wait(0)
            -- Handled after the refresh, before the request that waits runs.
            vim.api.nvim_chan_send(t1.chan, '\r\nR2\027]133;A\007\027[6n')
          end)
          -- The refresh timer refreshes t2.
          vim.api.nvim_chan_send(t2.chan, 'x')
          vim.wait(10000, function()
            return #_G.seen == 2
          end)
          return { seen = _G.seen, input = table.concat(t1.input) }
        end)
        eq({ { { 2, 0 }, '' }, { { 4, 0 }, '' } }, res.seen)
        -- What the terminal sends after each request waits for its handlers.
        eq('\027[2;1R\027[4;1R', res.input)
      end)

      it('keeps them while autocommands are blocked again', function()
        local seen = exec_lua(function()
          local t1, t2, t3 = _G.open(), _G.open(), _G.open()
          -- Refreshes t3, which waits for the refresh timer once it opens, so that the timer's
          -- refresh of t2 below doesn't refresh it too, before the requests that wait are resumed.
          vim.api.nvim_chan_send(t3.chan, 'z')
          assert(vim.wait(10000, function()
            return vim.api.nvim_buf_get_lines(t3.buf, 0, 1, true)[1] == 'z'
          end))
          _G.on_first_lines(t2, function()
            vim.api.nvim_chan_send(t1.chan, 'R1\027]133;A\007')
            vim.wait(0)
            -- Queues t3's refresh, for the end of its synchronized update, before the requests
            -- that wait are resumed, so that its callback handles their resumption.
            vim.api.nvim_chan_send(t3.chan, '\027[?2026hy\027[?2026l')
          end)
          _G.on_first_lines(t3, function()
            vim.wait(0)
          end)
          vim.api.nvim_chan_send(t2.chan, 'x')
          vim.wait(10000, function()
            return #_G.seen > 0
          end)
          return _G.seen
        end)
        eq({ { { 2, 0 }, '' } }, seen)
      end)
    end)

    -- A resize of the windows that waits for the refresh refreshes the terminal before the
    -- handlers run, even in a synchronized update, which the resize ends. The cursor's line is
    -- the one after the refresh, which can drop rows of history.
    it('refreshes for a resize that waits for the refresh #964', function()
      local function open_term()
        clear()
        command('autocmd! nvim.terminal TermRequest')
        return exec_lua(function()
          _G.seen = {}
          local term = vim.api.nvim_open_term(0, {})
          vim.api.nvim_create_autocmd('TermRequest', {
            callback = function(ev)
              local row = ev.data.cursor[1]
              local line = vim.api.nvim_buf_get_lines(ev.buf, row - 1, row, false)[1]
              table.insert(_G.seen, { ev.data.cursor, line })
            end,
          })
          return term
        end)
      end
      -- Splits the window, which gives the terminal a smaller height at its next refresh, and
      -- sends `output` before that refresh.
      local function split_and_send(term, output)
        exec_lua(function(chan, out)
          vim.cmd.split()
          vim.api.nvim_chan_send(chan, out)
        end, term, output)
        retry(nil, nil, function()
          eq(1, exec_lua('return #_G.seen'))
        end)
        return exec_lua('return _G.seen')
      end

      -- In a synchronized update.
      local term = open_term()
      api.nvim_chan_send(term, 'before\r\n')
      retry(nil, nil, function()
        eq({ 'before', '' }, api.nvim_buf_get_lines(0, 0, 2, true))
      end)
      api.nvim_chan_send(term, '\027[?2026hfirst\r\n')
      eq({ { { 3, 6 }, 'second' } }, split_and_send(term, 'second\027]133;B\007'))

      -- With history full, the smaller height drops the rows that it moves into history.
      term = open_term()
      command('setlocal scrollback=1')
      local height = api.nvim_win_get_height(0)
      local rows = {}
      for i = 1, height + 2 do
        rows[i] = ('row%d'):format(i)
      end
      api.nvim_chan_send(term, table.concat(rows, '\r\n'))
      retry(nil, nil, function()
        eq({ unpack(rows, 2) }, api.nvim_buf_get_lines(0, 0, -1, true))
      end)
      local seen = split_and_send(term, '\027]133;A\007$ ')
      local lines = api.nvim_buf_get_lines(0, 0, -1, true)
      eq('$ ', lines[#lines])
      eq({ { { #lines, 0 }, '$ ' } }, seen)
    end)

    it('does not cause hang in vim.wait() #32753', function()
      local screen = Screen.new(50, 10)

      exec_lua(function()
        local term = vim.api.nvim_open_term(0, {})

        -- Write OSC sequence with pending scrollback. TermRequest will
        -- reschedule itself onto an event queue until the pending scrollback is
        -- processed (i.e. the terminal is refreshed).
        vim.api.nvim_chan_send(term, string.format('%s\027]133;;\007', string.rep('a\n', 100)))

        -- vim.wait() drains the event queue. The terminal won't be refreshed
        -- until the event queue is empty. This test ensures that TermRequest
        -- does not continuously reschedule itself onto the same event queue,
        -- causing an infinite loop.
        vim.wait(100)
      end)

      screen:expect([[
        ^a                                                 |
        a                                                 |*8
                                                          |
      ]])
    end)

    describe('no heap-use-after-free after', function()
      local term

      before_each(function()
        term = exec_lua(function()
          vim.api.nvim_create_autocmd('TermRequest', { callback = function() end })
          return vim.api.nvim_open_term(0, {})
        end)
      end)

      it('wiping buffer with pending TermRequest #37226', function()
        exec_lua(function()
          vim.api.nvim_chan_send(term, '\027]8;;https://example.com\027\\')
          vim.api.nvim_buf_delete(0, { force = true })
        end)
        assert_alive()
      end)

      it('unloading buffer with pending TermRequest #37226', function()
        api.nvim_create_buf(true, false) -- Create a buffer to switch to.
        exec_lua(function()
          vim.api.nvim_chan_send(term, '\027]8;;https://example.com\027\\')
          vim.api.nvim_buf_delete(0, { force = true, unload = true })
        end)
        assert_alive()
      end)
    end)
  end)

  it('no heap-buffer-overflow when using jobstart("echo",{term=true}) #3161', function()
    local testfilename = 'Xtestfile-functional-terminal-buffers_spec'
    write_file(testfilename, 'aaaaaaaaaaaaaaaaaaaaaaaaaaaa')
    finally(function()
      os.remove(testfilename)
    end)
    feed(':edit ' .. testfilename .. '<CR>')
    -- Move cursor away from the beginning of the line
    feed('$')
    -- Let jobstart(…,{term=true}) modify the buffer
    fn.jobstart('echo', { term = true })
    assert_alive()
    command('bdelete!')
  end)

  it('no heap-buffer-overflow when sending long line with nowrap #11548', function()
    command('set nowrap | autocmd TermOpen * startinsert')
    feed(':call feedkeys("4000ai\\<esc>:terminal!\\<cr>")<CR>')
    assert_alive()
  end)

  it('truncates the size of grapheme clusters', function()
    local chan = api.nvim_open_term(0, {})
    local composing = ('a̳'):sub(2)
    api.nvim_chan_send(chan, 'a' .. composing:rep(20))
    retry(nil, nil, function()
      eq('a' .. composing:rep(15), api.nvim_get_current_line())
    end)
  end)

  -- A cluster keeps every character that fits in a cell's 31 bytes, whatever its length, and
  -- stops at the first one that doesn't, also when the rest arrives in a later write (#819).
  -- A cell that the program returns to after printing elsewhere takes another character if its
  -- cluster wasn't cut and the character fits (#829).
  it('keeps the start of a cluster that a cell cannot hold #819', function()
    local chan = api.nvim_open_term(0, {})
    local m2, m3, m4 = '\204\179', '\226\131\144', '\240\157\133\167' -- U+0333, U+20D0, U+1D167
    api.nvim_chan_send(chan, 'a' .. m3:rep(20) .. '\r\n')
    api.nvim_chan_send(chan, 'a' .. m3:rep(9) .. m4 .. m2 .. '\r\n')
    api.nvim_chan_send(chan, 'a' .. m3:rep(9) .. m4)
    api.nvim_chan_send(chan, m2 .. '\r\n')
    api.nvim_chan_send(chan, 'a' .. m2:rep(10))
    api.nvim_chan_send(chan, m2:rep(10) .. '\r\n')
    api.nvim_chan_send(chan, 'a' .. m3:rep(9) .. m4 .. 'Z\27[D' .. m2 .. '\r\n')
    api.nvim_chan_send(chan, 'a' .. m2:rep(14) .. 'Z\27[D' .. m2 .. '\r\n')
    api.nvim_chan_send(chan, 'a' .. m2:rep(13) .. 'Z\27[D' .. m4 .. '\r\n')
    retry(nil, nil, function()
      eq({
        'a' .. m3:rep(10),
        'a' .. m3:rep(9),
        'a' .. m3:rep(9),
        'a' .. m2:rep(15),
        'a' .. m3:rep(9) .. 'Z',
        'a' .. m2:rep(15) .. 'Z',
        'a' .. m2:rep(13) .. m4 .. 'Z',
      }, api.nvim_buf_get_lines(0, 0, 7, false))
    end)
  end)

  -- A cell keeps whether its cluster was cut wherever edits, scrolls, resizes and history move
  -- it, so a mark sent to it after printing elsewhere joins a cluster that wasn't cut if it fits,
  -- and is dropped from one that was, which keeps the start of its cluster (#829).
  it('keeps whether a cluster was cut wherever its cell goes #829', function()
    local m2, m4 = '\204\179', '\240\157\133\167' -- U+0333 (2 bytes) and U+1D167 (4 bytes)
    -- 29 bytes, which another U+0333 fits. U+1D167 doesn't, so `cut` leaves the same text, cut.
    local whole, cut = 'a' .. m2:rep(14), 'a' .. m2:rep(14) .. m4
    local more, x = whole .. m2, ('x'):rep(70)
    local wide = '\239\188\144' .. m2:rep(13) -- U+FF10, 2 columns wide, also 29 bytes
    local function lines()
      local got = api.nvim_buf_get_lines(0, 0, -1, false)
      for i, line in ipairs(got) do
        got[i] = line:gsub('%s+$', '')
      end
      while got[#got] == '' do
        table.remove(got)
      end
      return got
    end
    for _, case in ipairs({
      -- The cursor moves back.
      {
        send = whole .. 'Z\r\n' .. cut .. 'Z',
        moved = { whole .. 'Z', whole .. 'Z' },
        marks = '\027[1;2H' .. m2 .. '\027[2;2H' .. m2,
        want = { more .. 'Z', whole .. 'Z' },
      },
      -- A mark after a wide character joins the cluster in its first column.
      {
        send = wide .. 'Z\r\n' .. wide .. m4 .. 'Z',
        moved = { wide .. 'Z', wide .. 'Z' },
        marks = '\027[1;3H' .. m2 .. '\027[2;3H' .. m2,
        want = { wide .. m2 .. 'Z', wide .. 'Z' },
      },
      -- ICH moves the cells right.
      {
        send = whole .. 'Z\r\n' .. cut .. 'Z\027[1;1H\027[2@\027[2;1H\027[2@',
        moved = { '  ' .. whole .. 'Z', '  ' .. whole .. 'Z' },
        marks = '\027[1;4H' .. m2 .. '\027[2;4H' .. m2,
        want = { '  ' .. more .. 'Z', '  ' .. whole .. 'Z' },
      },
      -- A scroll between left and right margins copies the cells to the row above.
      {
        send = 'w\r\n' .. whole .. 'Z\r\n' .. cut .. 'Z\027[?69h\027[1;10s\027[1;3r\027[S',
        moved = { whole .. 'Z', whole .. 'Z' },
        marks = '\027[r\027[?69l\027[1;2H' .. m2 .. '\027[2;2H' .. m2,
        want = { more .. 'Z', whole .. 'Z' },
      },
      -- A scroll down moves the last cluster printed, which was cut, from where it was printed and
      -- brings one that wasn't cut there.
      {
        send = whole .. '\r\n' .. cut .. '\027[T',
        moved = { '', whole, whole },
        marks = '\027[2;2H' .. m2 .. '\027[3;2H' .. m2,
        want = { '', more, whole },
      },
      -- REP repeats the cluster as it is, cut or not.
      {
        send = whole .. '\027[2bZ\r\n' .. cut .. '\027[2bZ',
        moved = { whole:rep(3) .. 'Z', whole:rep(3) .. 'Z' },
        marks = '\027[1;3H' .. m2 .. '\027[2;3H' .. m2,
        want = { whole .. more .. whole .. 'Z', whole:rep(3) .. 'Z' },
      },
      -- A narrower window re-wraps the lines, which moves the cells to the next row.
      {
        send = x .. whole .. 'Z\r\n' .. x .. cut .. 'Z',
        cmd = 'set columns=60',
        moved = { x .. whole .. 'Z', x .. whole .. 'Z' },
        marks = '\027[2;12H' .. m2 .. '\027[4;12H' .. m2,
        want = { x .. more .. 'Z', x .. whole .. 'Z' },
      },
      -- A taller window takes the rows back from history.
      {
        before = 'resize 2',
        send = whole .. 'Z\r\n' .. cut .. 'Z\r\ny\r\nw',
        cmd = 'resize 6',
        moved = { whole .. 'Z', whole .. 'Z', 'y', 'w' },
        marks = '\027[1;2H' .. m2 .. '\027[2;2H' .. m2,
        want = { more .. 'Z', whole .. 'Z', 'y', 'w' },
      },
      -- A cluster written over a cut one wasn't cut.
      {
        send = cut .. 'Z\r' .. whole .. 'Z',
        moved = { whole .. 'Z' },
        marks = '\027[1;2H' .. m2,
        want = { more .. 'Z' },
      },
    }) do
      clear()
      if case.before then
        command(case.before)
      end
      local chan = open_term_with_input()
      api.nvim_chan_send(chan, case.send)
      retry(nil, nil, function()
        eq(case.moved, lines(), case.send)
      end)
      if case.cmd then
        command(case.cmd)
        wait_term_size(chan, api.nvim_win_get_height(0), api.nvim_win_get_width(0))
        retry(nil, nil, function()
          eq(case.moved, lines(), case.cmd)
        end)
      end
      api.nvim_chan_send(chan, case.marks)
      retry(nil, nil, function()
        eq(case.want, lines(), case.send)
      end)
    end
  end)

  -- A 5- or 6-byte form after a cluster that ends in a Prepend character joined the cluster and
  -- overflowed the cell's text (#828). Each of its bytes is U+FFFD (#820), as in master.
  it('shows a 5- or 6-byte form after a long cluster as U+FFFD #828', function()
    local chan = api.nvim_open_term(0, {})
    local reph, sign = '\224\181\142', '\216\128' -- U+0D4E and U+0600, Prepend characters
    local six, five = '\253\191\191\191\191\191', '\251\191\191\191\191'
    local fffd = '\239\191\189'
    api.nvim_chan_send(chan, reph .. sign:rep(12) .. six .. 'x\r\n') -- 27 bytes
    api.nvim_chan_send(chan, sign:rep(13) .. six .. 'x\r\n') -- 26 bytes
    api.nvim_chan_send(chan, reph .. sign:rep(12) .. five .. 'x\r\n') -- 27 bytes
    retry(nil, nil, function()
      eq({
        reph .. sign:rep(12) .. fffd:rep(6) .. 'x',
        sign:rep(13) .. fffd:rep(6) .. 'x',
        reph .. sign:rep(12) .. fffd:rep(5) .. 'x',
      }, api.nvim_buf_get_lines(0, 0, 3, false))
    end)
    assert_alive()
  end)

  it('handles extended grapheme clusters', function()
    local screen = Screen.new(50, 7)
    feed 'i'
    local chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(chan, '🏴‍☠️ yarrr')
    screen:expect([[
      🏴‍☠️ yarrr^                                          |
                                                        |*5
      {5:-- TERMINAL --}                                    |
    ]])
    eq('🏴‍☠️ yarrr', api.nvim_get_current_line())
  end)

  it('[Process exited] message does not hide last line #42334', function()
    local screen = Screen.new(50, 7)
    local chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(chan, ('meow\r\n'):rep(10) .. 'LAST LINE')
    fn.chanclose(chan)
    feed('i')
    screen:expect([[
      meow                                              |*4
      LAST LINE                                         |
      ^[Terminal closed]                                 |
      {5:-- TERMINAL --}                                    |
    ]])
  end)

  it('handles split UTF-8 sequences #16245', function()
    local screen = Screen.new(50, 10)
    fn.jobstart({ testprg('shell-test'), 'UTF-8' }, { term = true })
    screen:expect([[
      ^å                                                 |
      ref: å̲                                            |
      1: å̲                                              |
      2: å̲                                              |
      3: å̲                                              |
                                                        |
      [Process exited 0]                                |
                                                        |*3
    ]])
    -- Test with Unicode char at right edge using a 4-wide terminal
    command('bwipe! | set laststatus=0 | 4vnew')
    fn.jobstart({ testprg('shell-test'), 'UTF-8' }, { term = true })
    screen:expect([[
      ^å   │                                             |
      ref:│{1:~                                            }|
       å̲  │{1:~                                            }|
      1: å̲│{1:~                                            }|
      2: å̲│{1:~                                            }|
      3: å̲│{1:~                                            }|
          │{1:~                                            }|
      [Pro│{1:~                                            }|
          │{1:~                                            }|
                                                        |
    ]])
  end)

  --- @param subcmd 'REP'|'REPFAST'
  local function check_term_rep(subcmd, count, scrollback)
    local screen = Screen.new(50, 7)
    api.nvim_set_option_value('scrollback', scrollback, {})
    local ns = api.nvim_create_namespace('nvim.terminal.exitmsg')
    exec_lua(function()
      vim.api.nvim_create_autocmd('TermClose', {
        callback = function(ev)
          vim.g.did_termclose = {
            buftype = vim.bo[ev.buf].buftype,
            exitmsg = #vim.api.nvim_buf_get_extmarks(ev.buf, ns, 0, -1, {}),
          }
        end,
      })
    end)
    fn.jobstart({ testprg('shell-test'), subcmd, count, 'TEST' }, { term = true })
    retry(nil, 10000 + count, function()
      eq(1, fn.exists('g:did_termclose'))
    end)
    -- If this passes but the screen lacks the exit message, then it was placed but not drawn.
    -- If it fails, `did_termclose` shows what the default TermClose handler did. #43157
    eq(
      { { 1, api.nvim_buf_line_count(0) - 1, 0 } },
      api.nvim_buf_get_extmarks(0, ns, 0, -1, {}),
      vim.inspect(api.nvim_get_var('did_termclose'))
    )
    feed('i')
    screen:expect(([[
      %d: TEST{MATCH: +}|
      %d: TEST{MATCH: +}|
      %d: TEST{MATCH: +}|
      %d: TEST{MATCH: +}|
      %d: TEST{MATCH: +}|
      ^[Process exited 0]                                |
      {5:-- TERMINAL --}                                    |
    ]]):format(count - 5, count - 4, count - 3, count - 2, count - 1))
    local lines = api.nvim_buf_get_lines(0, 0, -1, true)
    local start = math.max(count + 1 - scrollback - 6, 0)
    for i = start, count - 1 do
      eq(('%d: TEST'):format(i), lines[i - start + 1])
    end
    eq('', lines[#lines])
    eq(count - start + 1, #lines)
  end

  it('does not drop data when job exits immediately after output #3030', function()
    check_term_rep('REPFAST', 20000, 30000)
  end)

  it('does not drop data when autocommands poll for events #37559', function()
    api.nvim_create_autocmd('BufFilePre', { command = 'sleep 50m', nested = true })
    api.nvim_create_autocmd('BufFilePost', { command = 'sleep 50m', nested = true })
    api.nvim_create_autocmd('TermOpen', { command = 'sleep 50m', nested = true })
    -- REP pauses 1 ms every 100 lines, so each autocommand processes some output.
    check_term_rep('REP', 20000, 30000)
  end)

  describe('scrollback is correct if all output is drained by', function()
    for _, event in ipairs({ 'BufFilePre', 'BufFilePost', 'TermOpen' }) do
      describe(('%s autocommand that lasts for'):format(event), function()
        for _, delay in ipairs({ 5, 15, 25 }) do
          -- Terminal refresh delay is 10 ms.
          it(('%.1f * terminal refresh delay'):format(delay / 10), function()
            local cmd = ('sleep %dm'):format(delay)
            api.nvim_create_autocmd(event, { command = cmd, nested = true })
            check_term_rep('REPFAST', 200, 10000)
          end)
        end
      end)
    end
  end)

  it('exit message is shown if process exits before default TermOpen handler #43157', function()
    -- Without --headless, Nvim waits for a UI before it creates the default autocommands, so this
    -- TermOpen handler is called before the default one.
    clear({ args_rm = { '--headless' } })
    api.nvim_create_autocmd('TermOpen', {
      command = [[call wait(10000, 'exists("g:did_termclose")')]],
      nested = true,
    })
    check_term_rep('REPFAST', 200, 10000)
  end)

  it('exit message of a reused buffer is replaced by the new process #329', function()
    local ns = api.nvim_create_namespace('nvim.terminal.exitmsg')
    local function exitmsgs()
      local msgs = {}
      for _, mark in ipairs(api.nvim_buf_get_extmarks(0, ns, 0, -1, { details = true })) do
        table.insert(msgs, mark[4].virt_text[1][1])
      end
      return msgs
    end
    fn.jobstart({ testprg('shell-test'), 'EXIT', '3' }, { term = true })
    retry(nil, nil, function()
      eq({ '[Process exited 3]' }, exitmsgs())
    end)
    command('setlocal nomodified')
    local id = fn.jobstart({ testprg('tty-test') }, { term = true })
    -- The old message goes as soon as the new process starts.
    eq({}, exitmsgs())
    fn.jobstop(id)
    retry(nil, nil, function()
      local msgs = exitmsgs()
      eq(1, #msgs)
      matches('^%[Process exited %-?%d+%]$', msgs[1])
    end)
  end)

  it('scrollback is correct if buffer update callbacks poll for uv events', function()
    -- Use vim.regex:match_str(), which may poll for uv events.
    exec_lua(function()
      local regex = vim.regex([[^\d\+: TEST]])
      _G.matched_lines = {} --- @type table<string,boolean>
      vim.api.nvim_create_autocmd('TermOpen', {
        callback = function(ev)
          vim.api.nvim_buf_attach(ev.buf, false, {
            on_lines = function(_, buf, _, first, _, last, _)
              local lines = vim.api.nvim_buf_get_lines(buf, first, last, true)
              for _, line in ipairs(lines) do
                if regex:match_str(line) then
                  _G.matched_lines[vim.trim(line)] = true
                end
              end
            end,
          })
        end,
      })
    end)
    -- Use a 'scrollback' value smaller than the number of printed lines.
    -- REP pauses 1 ms every 100 lines, so this can take at least 20 refresh cycles.
    check_term_rep('REP', 20000, 10000)
    -- Check that buffer update callbacks have seen all output lines.
    local matched_lines = exec_lua('return _G.matched_lines')
    for i = 0, 19999 do
      local line = ('%d: TEST'):format(i)
      eq(true, matched_lines[line], line)
    end
  end)

  describe('lets buffer update callbacks run any code while it writes its lines #950', function()
    local function rows(first, last)
      local l = {}
      for i = first, last do
        l[#l + 1] = ('row%d'):format(i)
      end
      return l
    end

    it('such as a redraw', function()
      local screen = Screen.new(30, 7)
      local chan = api.nvim_open_term(0, {})
      exec_lua(function()
        vim.api.nvim_buf_attach(0, false, {
          on_lines = function()
            vim.cmd.redraw()
          end,
          on_bytes = function()
            vim.cmd.redraw()
          end,
        })
      end)
      api.nvim_chan_send(chan, 'row1\r\nrow2')
      screen:expect([[
        ^row1                          |
        row2                          |
                                      |*5
      ]])
      -- A shrink deletes the empty lines at the bottom. The window shows the same rows before
      -- and after, so wait for the lines.
      screen:try_resize(30, 4)
      retry(nil, nil, function()
        eq({ 'row1', 'row2', '' }, api.nvim_buf_get_lines(0, 0, -1, true))
      end)
      screen:try_resize(30, 7)
      retry(nil, nil, function()
        eq({ 'row1', 'row2', '', '', '', '' }, api.nvim_buf_get_lines(0, 0, -1, true))
      end)
      -- History drops its oldest lines when it gets more than 'scrollback'.
      command('setlocal scrollback=3')
      api.nvim_chan_send(chan, '\r\n' .. table.concat(rows(3, 12), '\r\n'))
      screen:expect([[
        ^row4                          |
        row5                          |
        row6                          |
        row7                          |
        row8                          |
        row9                          |
                                      |
      ]])
      eq(rows(4, 12), api.nvim_buf_get_lines(0, 0, -1, true))
      -- And when 'scrollback' gets lower.
      command('setlocal scrollback=1')
      screen:expect([[
        ^row6                          |
        row7                          |
        row8                          |
        row9                          |
        row10                         |
        row11                         |
                                      |
      ]])
      eq(rows(6, 12), api.nvim_buf_get_lines(0, 0, -1, true))
      -- And when it gets another line from the screen. A redraw while the terminal writes its
      -- lines can draw the same screen as at the end.
      api.nvim_chan_send(chan, '\r\nrow13')
      retry(nil, nil, function()
        eq(rows(7, 13), api.nvim_buf_get_lines(0, 0, -1, true))
      end)
    end)

    -- The terminal writes such output after it writes its lines, so that its lines match the
    -- rows that it counted when it started.
    it('such as output to the terminal', function()
      local screen = Screen.new(30, 7)
      local chan = api.nvim_open_term(0, {})
      command('setlocal scrollback=1')
      api.nvim_chan_send(chan, table.concat(rows(1, 12), '\r\n'))
      retry(nil, nil, function()
        eq(rows(6, 12), api.nvim_buf_get_lines(0, 0, -1, true))
      end)
      exec_lua(function(c)
        local sent = false
        vim.api.nvim_buf_attach(0, false, {
          on_lines = function()
            if not sent then
              sent = true
              vim.api.nvim_chan_send(c, '\r\nnested')
            end
          end,
        })
      end, chan)
      -- Adds row7 to history and drops row6, then the output adds row8 and drops row7.
      api.nvim_chan_send(chan, '\r\nrow13')
      screen:expect([[
        ^row8                          |
        row9                          |
        row10                         |
        row11                         |
        row12                         |
        row13                         |
                                      |
      ]])
      -- The end of a synchronized update refreshes the terminal before the next request, so a
      -- refresh still to come would change the lines first.
      api.nvim_chan_send(chan, '\027[?2026h\027[?2026l')
      local expected = rows(8, 13)
      expected[#expected + 1] = 'nested'
      eq(expected, api.nvim_buf_get_lines(0, 0, -1, true))

      -- While a shrink deletes the empty lines at the bottom.
      clear()
      screen = Screen.new(30, 7)
      chan = api.nvim_open_term(0, {})
      api.nvim_chan_send(chan, 'row1\r\nrow2')
      retry(nil, nil, function()
        eq({ 'row1', 'row2', '', '', '', '' }, api.nvim_buf_get_lines(0, 0, -1, true))
      end)
      exec_lua(function(c)
        local sent = false
        vim.api.nvim_buf_attach(0, false, {
          on_lines = function()
            if not sent then
              sent = true
              vim.api.nvim_chan_send(c, '\r\nrow3')
            end
          end,
        })
      end, chan)
      screen:try_resize(30, 4)
      screen:expect([[
        ^row1                          |
        row2                          |
        row3                          |
                                      |
      ]])
      eq({ 'row1', 'row2', 'row3' }, api.nvim_buf_get_lines(0, 0, -1, true))
    end)

    -- The terminal refreshes again after it writes its lines.
    local rewritten = rows(5, 12)
    rewritten[3] = 'ROW7'
    for _, case in ipairs({
      { 'adds lines to history', false, '\r\nrow13', rows(6, 13) },
      -- The program rewrites row7 on the screen, which keeps the number of lines.
      { 'rewrites its screen', true, '\027[1;1HROW7', rewritten },
    }) do
      it(("such as lowering 'scrollback' while it %s"):format(case[1]), function()
        local screen = Screen.new(30, 7)
        local chan = api.nvim_open_term(0, {})
        api.nvim_chan_send(chan, table.concat(rows(1, 12), '\r\n'))
        retry(nil, nil, function()
          eq(rows(1, 12), api.nvim_buf_get_lines(0, 0, -1, true))
        end)
        exec_lua(function(rewrite)
          local lowered = false
          vim.api.nvim_buf_attach(0, false, {
            on_lines = function(_, buf, _, _, last, new_last)
              if not lowered and (last == new_last) == rewrite then
                lowered = true
                vim.bo[buf].scrollback = 2
              end
            end,
          })
        end, case[2])
        api.nvim_chan_send(chan, case[3])
        local grid = {}
        for i = 1, 6 do
          grid[i] = (i == 1 and '^' or '') .. case[4][i] .. (' '):rep(30 - #case[4][i]) .. '|'
        end
        screen:expect(table.concat(grid, '\n') .. '\n' .. (' '):rep(30) .. '|\n')
        eq(case[4], api.nvim_buf_get_lines(0, 0, -1, true))
      end)
    end

    -- A refresh that ran at once would write the output in the middle of this one.
    it("such as output to the terminal and lowering 'scrollback'", function()
      local screen = Screen.new(30, 7)
      local chan = api.nvim_open_term(0, {})
      api.nvim_chan_send(chan, table.concat(rows(1, 12), '\r\n'))
      retry(nil, nil, function()
        eq(rows(1, 12), api.nvim_buf_get_lines(0, 0, -1, true))
      end)
      exec_lua(function(c)
        local done = false
        vim.api.nvim_buf_attach(0, false, {
          on_lines = function(_, buf)
            if not done then
              done = true
              vim.api.nvim_chan_send(c, '\r\nnested')
              vim.bo[buf].scrollback = 2
            end
          end,
        })
      end, chan)
      -- Adds row7 to history and keeps row6 and row7, then the output adds row8 and drops row6.
      api.nvim_chan_send(chan, '\r\nrow13')
      screen:expect([[
        ^row7                          |
        row8                          |
        row9                          |
        row10                         |
        row11                         |
        row12                         |
                                      |
      ]])
      api.nvim_chan_send(chan, '\027[?2026h\027[?2026l')
      local expected = rows(7, 13)
      expected[#expected + 1] = 'nested'
      eq(expected, api.nvim_buf_get_lines(0, 0, -1, true))
    end)
  end)

  it('handles unprintable chars', function()
    local screen = Screen.new(50, 7)
    feed 'i'
    local chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(chan, '\239\191\191') -- U+FFFF
    -- Drawn as one mark, in the one cell that the terminal gives it (#874).
    screen:expect([[
      {18:?}^                                                 |
                                                        |*5
      {5:-- TERMINAL --}                                    |
    ]])
    eq('\239\191\191', api.nvim_get_current_line())
  end)

  -- Only the sequences of the Unicode Standard's Table 3-7 are well-formed, and each maximal
  -- subpart of ill-formed input is one U+FFFD (section 3.9), as in master (#820).
  it('decodes UTF-8 as the Unicode Standard defines it #820', function()
    local chan = api.nvim_open_term(0, {})
    local function r(n)
      return ('\239\191\189'):rep(n)
    end
    local cases = {
      { '\244\144\128\128', r(4) }, -- U+110000
      { '\245\128\128\128', r(4) },
      { '\247\191\191\191', r(4) },
      { '\248\136\128\128\128', r(5) },
      { '\252\132\128\128\128\128', r(6) },
      { '\237\160\128', r(3) }, -- a surrogate
      { '\237\160\128\237\176\128', r(6) }, -- a surrogate pair
      { '\192\175', r(2) }, -- overlong
      { '\224\128\175', r(3) }, -- overlong
      { '\224\128A', r(2) .. 'A' },
      { '\244\144A', r(2) .. 'A' },
      { '\226\130', r(1) }, -- cut short
      { '\194A', r(1) .. 'A' },
      { '\240\144A', r(1) .. 'A' },
      { '\128\254', r(2) },
      { '\244\143\191\191', '\244\143\191\191' }, -- U+10FFFF
    }
    local expected = {}
    for i, c in ipairs(cases) do
      api.nvim_chan_send(chan, ('\27[%d;1Hx%sy'):format(i, c[1]))
      expected[i] = 'x' .. c[2] .. 'y'
    end
    retry(nil, nil, function()
      eq(expected, api.nvim_buf_get_lines(0, 0, #cases, false))
    end)
  end)

  -- A control character ends a sequence that it cuts short, so its U+FFFD is printed before the
  -- control takes effect, also when the control arrives in a later write (#820).
  it('prints U+FFFD before a control that cuts a sequence short #820', function()
    local chan = api.nvim_open_term(0, {})
    local fffd = '\239\191\189'
    api.nvim_chan_send(chan, '\27[1;1Hx\226\130\r\ny')
    api.nvim_chan_send(chan, '\27[3;1Hx\226\130')
    api.nvim_chan_send(chan, '\r\ny')
    api.nvim_chan_send(chan, '\27[5;1Hx\194\ty')
    api.nvim_chan_send(chan, '\27[6;1Hx\226\130\27[Dy')
    api.nvim_chan_send(chan, '\27[7;1Hx\226')
    api.nvim_chan_send(chan, '\130\172y') -- a sequence split across writes
    retry(nil, nil, function()
      eq({
        'x' .. fffd,
        'y',
        'x' .. fffd,
        'y',
        'x' .. fffd .. '      ' .. 'y',
        'xy',
        'x€y',
      }, api.nvim_buf_get_lines(0, 0, 7, false))
    end)
  end)

  -- A single shift leaves room for one character. When that is the U+FFFD of a sequence that
  -- the previous write left unfinished, the byte that ends the sequence is still printed (#820).
  it('keeps the byte that ends a sequence after a single shift #820', function()
    local chan = api.nvim_open_term(0, {})
    local fffd = '\239\191\189'
    api.nvim_chan_send(chan, '\27[1;1Hx\27N\194')
    api.nvim_chan_send(chan, 'Ay')
    api.nvim_chan_send(chan, '\27[2;1Hx\27O\226\130')
    api.nvim_chan_send(chan, 'Ay')
    api.nvim_chan_send(chan, '\27[3;1Hx\27N\226\130Ay')
    retry(nil, nil, function()
      eq(
        { 'x' .. fffd .. 'Ay', 'x' .. fffd .. 'Ay', 'x' .. fffd .. 'Ay' },
        api.nvim_buf_get_lines(0, 0, 3, false)
      )
    end)
  end)

  -- The character set in effect maps each character it covers, whatever text comes before it,
  -- and a single shift applies to one character, also a non-ASCII one, as in master (#831).
  it('maps line drawing after non-ASCII text #831', function()
    local chan = api.nvim_open_term(0, {})
    local fffd = '\239\191\189'
    local cases = {
      { '\27(0éq', 'é─' },
      { '\27(0qéq', '─é─' },
      { '\27(0q€q', '─€─' },
      { '\27)0\14éq\15', 'é─' }, -- G1, shifted in by SO
      { '\27*0\27Néq', 'éq' }, -- the single shift maps only é
      { '\27(0日q', '日─' },
      { '\27(0a\204\129q', '▒\204\129─' }, -- a combining mark between them
      { '\27(0\240\144qq', fffd .. '──' }, -- a sequence that q cuts short
    }
    local expected = {}
    for i, c in ipairs(cases) do
      api.nvim_chan_send(chan, ('\27[%d;1H'):format(i) .. c[1] .. '\27(B\27)B\27*B')
      expected[i] = c[2]
    end
    -- A sequence cut short at the end of a write, then line drawing.
    api.nvim_chan_send(chan, ('\27[%d;1H\27(0x\226\130'):format(#cases + 1))
    api.nvim_chan_send(chan, 'qq\27(B')
    expected[#cases + 1] = '│' .. fffd .. '──'
    retry(nil, nil, function()
      eq(expected, api.nvim_buf_get_lines(0, 0, #expected, false))
    end)
  end)

  -- DEC's line-drawing set from `_` to `~`, as master shows it: `y` and `z` are less than or equal
  -- to and greater than or equal to, as the VT100's chart names them (#833), and `_` stays as it is.
  it('shows the line-drawing set as master does #833', function()
    local chan = api.nvim_open_term(0, {})
    local sent = {}
    for c = 0x5f, 0x7e do
      sent[#sent + 1] = string.char(c)
    end
    api.nvim_chan_send(chan, '\27(0' .. table.concat(sent) .. '\27(B')
    -- stylua: ignore
    local expected = fn.list2str({
      0x5f, 0x25c6, 0x2592, 0x2409, 0x240c, 0x240d, 0x240a, 0xb0, 0xb1, 0x2424, 0x240b, 0x2518,
      0x2510, 0x250c, 0x2514, 0x253c, 0x23ba, 0x23bb, 0x2500, 0x23bc, 0x23bd, 0x251c, 0x2524,
      0x2534, 0x252c, 0x2502, 0x2264, 0x2265, 0x3c0, 0x2260, 0xa3, 0xb7,
    })
    retry(nil, nil, function()
      eq(expected, api.nvim_get_current_line())
    end)
  end)

  -- The VT100's United Kingdom set shows `#` as `£` and every other character as it is. As in
  -- master, any of the four slots can hold it, until another set replaces it (#834).
  it('shows # as £ in the United Kingdom set #834', function()
    local chan = api.nvim_open_term(0, {})
    local cases = {
      { '\27(A#aé#\27(B#', '£aé£#' },
      { '\27)A#\14#\15#', '#£#' }, -- G1, shifted in by SO
      { '\27*A\27N##', '£#' }, -- G2, by a single shift
      { '\27+A\27O##', '£#' }, -- G3, by a single shift
      { '\27(A\27(0#q', '#─' }, -- replaced by line drawing
      { '\27(A\0277\27(B\0278#', '£' }, -- restored by DECRC
    }
    local expected = {}
    for i, c in ipairs(cases) do
      api.nvim_chan_send(chan, ('\27[%d;1H'):format(i) .. c[1] .. '\27(B\27)B\27*B\27+B')
      expected[i] = c[2]
    end
    -- The set's # in a write of its own.
    api.nvim_chan_send(chan, ('\27[%d;1H\27(A#'):format(#cases + 1))
    api.nvim_chan_send(chan, '#\27(B')
    expected[#cases + 1] = '££'
    retry(nil, nil, function()
      eq(expected, api.nvim_buf_get_lines(0, 0, #expected, false))
    end)
  end)

  it("handles bell respecting 'belloff' and 'visualbell'", function()
    local screen = Screen.new(50, 7)
    local chan = api.nvim_open_term(0, {})

    command('set belloff=')
    api.nvim_chan_send(chan, '\a')
    screen:expect(function()
      eq({ true, false }, { screen.bell, screen.visual_bell })
    end)
    screen.bell = false

    command('set visualbell')
    api.nvim_chan_send(chan, '\a')
    screen:expect(function()
      eq({ false, true }, { screen.bell, screen.visual_bell })
    end)
    screen.visual_bell = false

    command('set belloff=term')
    api.nvim_chan_send(chan, '\a')
    screen:expect({
      condition = function()
        eq({ false, false }, { screen.bell, screen.visual_bell })
      end,
      unchanged = true,
    })

    command('set belloff=all')
    api.nvim_chan_send(chan, '\a')
    screen:expect({
      condition = function()
        eq({ false, false }, { screen.bell, screen.visual_bell })
      end,
      unchanged = true,
    })
  end)

  it('does not wipeout unrelated buffer after channel closes', function()
    local screen = Screen.new(50, 7)
    screen:set_default_attr_ids({
      [1] = { foreground = Screen.colors.Blue1, bold = true },
      [2] = { reverse = true },
      [31] = { background = Screen.colors.DarkGreen, foreground = Screen.colors.White, bold = true },
    })

    local old_buf = api.nvim_get_current_buf()
    command('new')
    fn.chanclose(api.nvim_open_term(0, {}))
    local term_buf = api.nvim_get_current_buf()
    screen:expect([[
      ^                                                  |
      [Terminal closed]                                 |
      {31:[Scratch] [-]                                     }|
                                                        |
      {1:~                                                 }|
      {2:[No Name]                                         }|
                                                        |
    ]])

    -- Autocommand should not result in the wrong buffer being wiped out.
    command('autocmd TermLeave * ++once wincmd p')
    feed('ii')
    screen:expect([[
      ^                                                  |
      {1:~                                                 }|*5
                                                        |
    ]])
    eq(old_buf, api.nvim_get_current_buf())
    eq(false, api.nvim_buf_is_valid(term_buf))

    term_buf = api.nvim_get_current_buf()
    fn.chanclose(api.nvim_open_term(term_buf, {}))
    screen:expect([[
      ^                                                  |
      [Terminal closed]                                 |
                                                        |*5
    ]])

    -- Autocommand should not result in a heap UAF if it frees the terminal prematurely.
    command('autocmd TermLeave * ++once bwipeout!')
    feed('ii')
    screen:expect([[
      ^                                                  |
      {1:~                                                 }|*5
                                                        |
    ]])
    eq(false, api.nvim_buf_is_valid(term_buf))
  end)

  it('no heap-use-after-free from autocmds when entering terminal mode', function()
    local buf = api.nvim_get_current_buf()
    local chan = api.nvim_open_term(0, {})
    command('autocmd TermEnter,ModeChanged * ++once bwipeout!')
    feed('i')
    eq(false, api.nvim_buf_is_valid(buf))
    eq({}, api.nvim_get_chan_info(chan))
    eq('n', fn.mode())

    -- Remain in Terminal mode if autocmds put us in a different terminal.
    buf = api.nvim_get_current_buf()
    chan = api.nvim_open_term(0, {})
    command('autocmd TermEnter,ModeChanged * ++once bwipeout! | let g:chan = nvim_open_term(0, {})')
    feed('i')
    eq(false, api.nvim_buf_is_valid(buf))
    eq({}, api.nvim_get_chan_info(chan))
    eq(api.nvim_get_current_buf(), api.nvim_get_chan_info(eval('g:chan')).buffer)
    eq('t', fn.mode())
  end)

  local enew_screen = [[
    ^                                                  |
    {1:~                                                 }|*5
                                                      |
  ]]

  local function test_enew_in_buf_with_running_term(env)
    describe('editing a new file', function()
      it('hides terminal buffer ignoring bufhidden=wipe', function()
        local old_snapshot = env.screen:get_snapshot()
        command('setlocal bufhidden=wipe')
        command('enew')
        neq(env.buf, api.nvim_get_current_buf())
        env.screen:expect(enew_screen)
        feed('<C-^>')
        eq(env.buf, api.nvim_get_current_buf())
        env.screen:expect(old_snapshot)
      end)
    end)
  end

  local function test_open_term_in_buf_with_running_term(env)
    describe('does not allow opening another terminal', function()
      it('with jobstart() in same buffer', function()
        eq(
          ('Vim:Terminal already connected to buffer %d'):format(env.buf),
          pcall_err(fn.jobstart, { testprg('tty-test') }, { term = true })
        )
        env.screen:expect_unchanged()
      end)

      it('with nvim_open_term() in same buffer', function()
        eq(
          ('Terminal already connected to buffer %d'):format(env.buf),
          pcall_err(api.nvim_open_term, env.buf, {})
        )
        env.screen:expect_unchanged()
      end)
    end)
  end

  describe('with running terminal job', function()
    local env = {}

    before_each(function()
      env.screen = Screen.new(50, 7)
      fn.jobstart({ testprg('tty-test') }, { term = true })
      env.screen:expect([[
        ^tty ready                                         |
                                                          |*6
      ]])
      env.buf = api.nvim_get_current_buf()
      api.nvim_set_option_value('modified', false, { buf = env.buf })
    end)

    test_enew_in_buf_with_running_term(env)
    test_open_term_in_buf_with_running_term(env)
  end)

  describe('with open nvim_open_term() channel', function()
    local env = {}

    before_each(function()
      env.screen = Screen.new(50, 7)
      local chan = api.nvim_open_term(0, {})
      api.nvim_chan_send(chan, 'TEST')
      env.screen:expect([[
        ^TEST                                              |
                                                          |*6
      ]])
      env.buf = api.nvim_get_current_buf()
      api.nvim_set_option_value('modified', false, { buf = env.buf })
    end)

    test_enew_in_buf_with_running_term(env)
    test_open_term_in_buf_with_running_term(env)
  end)

  local function test_enew_in_buf_with_finished_term(env)
    describe('editing a new file', function()
      it('hides terminal buffer with bufhidden=hide', function()
        local old_snapshot = env.screen:get_snapshot()
        command('setlocal bufhidden=hide')
        command('enew')
        neq(env.buf, api.nvim_get_current_buf())
        env.screen:expect(enew_screen)
        feed('<C-^>')
        eq(env.buf, api.nvim_get_current_buf())
        env.screen:expect(old_snapshot)
      end)

      it('wipes terminal buffer with bufhidden=wipe', function()
        command('setlocal bufhidden=wipe')
        command('enew')
        neq(env.buf, api.nvim_get_current_buf())
        eq(false, api.nvim_buf_is_valid(env.buf))
        env.screen:expect(enew_screen)
        feed('<C-^>')
        env.screen:expect([[
          ^                                                  |
          {1:~                                                 }|*5
          {9:E23: No alternate file}                            |
        ]])
      end)
    end)
  end

  local function test_open_term_in_buf_with_finished_term(env)
    describe('does not leak memory when opening another terminal', function()
      describe('with jobstart() in same buffer', function()
        it('in Normal mode', function()
          fn.jobstart({ testprg('tty-test') }, { term = true })
          env.screen:expect([[
            ^tty ready                                         |
                                                              |*6
          ]])
        end)

        it('in Terminal mode', function()
          feed('i')
          eq({ blocking = false, mode = 't' }, api.nvim_get_mode())
          fn.jobstart({ testprg('tty-test') }, { term = true })
          env.screen:expect([[
            tty ready                                         |
            ^                                                  |
                                                              |*4
            {5:-- TERMINAL --}                                    |
          ]])
        end)
      end)

      describe('with nvim_open_term() in same buffer', function()
        it('in Normal mode', function()
          local chan = api.nvim_open_term(env.buf, {})
          api.nvim_chan_send(chan, 'OTHER')
          env.screen:expect([[
            ^OTHER                                             |
                                                              |*6
          ]])
        end)

        it('in Terminal mode', function()
          feed('i')
          eq({ blocking = false, mode = 't' }, api.nvim_get_mode())
          local chan = api.nvim_open_term(env.buf, {})
          api.nvim_chan_send(chan, 'OTHER')
          env.screen:expect([[
            OTHER^                                             |
                                                              |*5
            {5:-- TERMINAL --}                                    |
          ]])
        end)
      end)
    end)
  end

  describe('with exited terminal job', function()
    local env = {}

    before_each(function()
      env.screen = Screen.new(50, 7)
      fn.jobstart({ testprg('shell-test') }, { term = true })
      env.screen:expect([[
        ^ready $                                           |
        [Process exited 0]                                |
                                                          |*5
      ]])
      env.buf = api.nvim_get_current_buf()
      api.nvim_set_option_value('modified', false, { buf = env.buf })
    end)

    test_enew_in_buf_with_finished_term(env)
    test_open_term_in_buf_with_finished_term(env)
  end)

  describe('with closed nvim_open_term() channel', function()
    local env = {}

    before_each(function()
      env.screen = Screen.new(50, 7)
      local chan = api.nvim_open_term(0, {})
      api.nvim_chan_send(chan, 'TEST')
      fn.chanclose(chan)
      env.screen:expect([[
        ^TEST                                              |
        [Terminal closed]                                 |
                                                          |*5
      ]])
      env.buf = api.nvim_get_current_buf()
      api.nvim_set_option_value('modified', false, { buf = env.buf })
    end)

    test_enew_in_buf_with_finished_term(env)
    test_open_term_in_buf_with_finished_term(env)
  end)

  it('with nvim_open_term() channel and only 1 line is not reused by :enew', function()
    command('1new')
    local oldbuf = api.nvim_get_current_buf()
    api.nvim_open_term(oldbuf, {})
    eq({ mode = 'nt', blocking = false }, api.nvim_get_mode())
    feed('i')
    eq({ mode = 't', blocking = false }, api.nvim_get_mode())
    feed([[<C-\><C-N>]])
    eq({ mode = 'nt', blocking = false }, api.nvim_get_mode())

    command('enew')
    neq(oldbuf, api.nvim_get_current_buf())
    eq({ mode = 'n', blocking = false }, api.nvim_get_mode())
    feed('i')
    eq({ mode = 'i', blocking = false }, api.nvim_get_mode())
    feed('<Esc>')
    eq({ mode = 'n', blocking = false }, api.nvim_get_mode())

    command('buffer #')
    eq(oldbuf, api.nvim_get_current_buf())
    eq({ mode = 'nt', blocking = false }, api.nvim_get_mode())
    feed('i')
    eq({ mode = 't', blocking = false }, api.nvim_get_mode())
    feed([[<C-\><C-N>]])
    eq({ mode = 'nt', blocking = false }, api.nvim_get_mode())
  end)

  it('does not allow OptionSet or b:term_title watcher to delete buffer', function()
    local chan = exec_lua([[
      local au = vim.api.nvim_create_autocmd('OptionSet', { command = 'bwipeout!' })
      local chan = vim.api.nvim_open_term(0, {})
      vim.api.nvim_del_autocmd(au)
      return chan
    ]])
    matches('^E937: ', api.nvim_get_vvar('errmsg'))
    api.nvim_set_vvar('errmsg', '')
    api.nvim_chan_send(chan, '\027]2;SOME_TITLE\007')
    eq('SOME_TITLE', api.nvim_buf_get_var(0, 'term_title'))
    command([[call dictwatcheradd(b:, 'term_title', {-> execute('bwipe!')})]])
    api.nvim_chan_send(chan, '\027]2;OTHER_TITLE\007')
    eq('OTHER_TITLE', api.nvim_buf_get_var(0, 'term_title'))
    matches('^E937: ', api.nvim_get_vvar('errmsg'))
  end)

  it('lets b:term_title watchers redraw and use terminals #531', function()
    local chan = api.nvim_open_term(0, {})
    api.nvim_set_var('chan', chan)
    n.exec([[
      let g:log = []
      function OnTitle(d, k, z) abort
        call add(g:log, 'start ' .. a:z.new)
        redraw
        call chansend(g:chan, 'x')
        call nvim_open_term(nvim_create_buf(v:false, v:true), {})
        call add(g:log, 'end ' .. a:z.new)
      endfunction
      call dictwatcheradd(b:, 'term_title', 'OnTitle')
    ]])
    api.nvim_chan_send(chan, 'A\027]2;t1\007B\027]2;t2\007C')
    eq({ 'start t1', 'end t1', 'start t2', 'end t2' }, api.nvim_get_var('log'))
    eq('t2', api.nvim_buf_get_var(0, 'term_title'))
    -- Neovim loses what the watcher writes into the terminal while it processes output. Nero
    -- writes it after that output (MAINTAIN.md, "Intentional differences from Neovim").
    retry(nil, nil, function()
      eq({ 'ABCxx' }, api.nvim_buf_get_lines(0, 0, 1, false))
    end)
    assert_alive()
  end)

  it('lets a b:term_title watcher close its terminal #531', function()
    local chan = api.nvim_open_term(0, {})
    api.nvim_set_var('chan', chan)
    command([[call dictwatcheradd(b:, 'term_title', {-> chanclose(g:chan)})]])
    api.nvim_chan_send(chan, 'A\027]2;t\007B')
    eq('t', api.nvim_buf_get_var(0, 'term_title'))
    retry(nil, nil, function()
      eq({ 'AB' }, api.nvim_buf_get_lines(0, 0, 1, false))
    end)
    assert_alive()
  end)

  it('keeps replies and b:term_title watchers in output order #531', function()
    exec_lua(function()
      _G.log = {}
      local chan = vim.api.nvim_open_term(0, {
        on_input = function(_, _, _, data)
          table.insert(_G.log, data)
        end,
      })
      vim.cmd(
        [[call dictwatcheradd(b:, 'term_title', {d, k, z -> luaeval('table.insert(_G.log, _A)', z.new)})]]
      )
      vim.api.nvim_chan_send(chan, '\027[5n\027]2;title\007\027[6n')
    end)
    retry(nil, nil, function()
      eq({ '\027[0n', 'title', '\027[1;1R' }, exec_lua('return _G.log'))
    end)
  end)

  -- The job prints OSC 2. On Windows the console host passes the title on as OSC 0.
  local titled_job = { testprg('shell-test'), '-t', '\027]2;SOME_TITLE\007' }

  describe('lets a b:term_title watcher wait when a job sets the title #533', function()
    --- Starts the job in a buffer whose `b:term_title` watcher runs `body` when the title is
    --- SOME_TITLE. Returns a screen.
    local function watch_job_title(body)
      local screen = Screen.new(50, 7)
      api.nvim_set_var('prog', testprg('shell-test'))
      n.exec(([[
        function OnTitle(d, k, z) abort
          if a:z.new ==# 'SOME_TITLE'
            %s
          endif
        endfunction
        call dictwatcheradd(b:, 'term_title', 'OnTitle')
      ]]):format(body))
      fn.jobstart(titled_job, { term = true })
      return screen
    end

    it('at the hit-enter prompt of an error', function()
      local screen = watch_job_title([[echoerr 'title error']])
      screen:expect({ any = 'title error.*Press ENTER' })
      feed('<CR>')
      eq('SOME_TITLE', api.nvim_buf_get_var(0, 'term_title'))
      assert_alive()
    end)

    it('in input()', function()
      local screen = watch_job_title([[let g:answer = input('Answer: ')]])
      screen:expect({ any = 'Answer: ' })
      feed('yes<CR>')
      eq('yes', api.nvim_get_var('answer'))
      assert_alive()
    end)

    it('in jobwait()', function()
      watch_job_title([[let g:waited = jobwait([jobstart([g:prog, 'EXIT', '3'])])]])
      retry(nil, nil, function()
        eq({ 3 }, api.nvim_get_var('waited'))
      end)
      assert_alive()
    end)
  end)

  it('sets the title of a job before TermRequest handlers see it #533', function()
    exec_lua(function()
      _G.titles = {}
      vim.api.nvim_create_autocmd('TermRequest', {
        callback = function(ev)
          local title = ev.data.sequence:match('^\027%][02];(.*)')
          if title then
            table.insert(_G.titles, { title, vim.b[ev.buf].term_title })
          end
        end,
      })
    end)
    fn.jobstart(titled_job, { term = true })
    retry(nil, nil, function()
      local titles = exec_lua('return _G.titles')
      eq({ 'SOME_TITLE', 'SOME_TITLE' }, titles[#titles])
    end)
    for _, title in ipairs(exec_lua('return _G.titles')) do
      eq(title[1], title[2])
    end
  end)

  it('sets the title of a job before jobwait() returns #533', function()
    eq(
      'SOME_TITLE',
      exec_lua(function(job)
        vim.fn.jobwait({ vim.fn.jobstart(job, { term = true }) })
        return vim.b.term_title
      end, titled_job)
    )
  end)

  it('using NameBuff in BufFilePre does not interfere with buffer rename', function()
    local oldbuf = api.nvim_get_current_buf()
    n.exec([[
      file Xoldfile
      new Xotherfile
      wincmd w
      let g:BufFilePre_bufs = []
      let g:BufFilePost_bufs = []
      autocmd BufFilePre * call add(g:BufFilePre_bufs, [bufnr(), bufname()])
      autocmd BufFilePost * call add(g:BufFilePost_bufs, [bufnr(), bufname()])
      autocmd BufFilePre,BufFilePost * call execute('ls')
    ]])
    fn.jobstart({ testprg('shell-test') }, { term = true })
    eq({ { oldbuf, 'Xoldfile' } }, api.nvim_get_var('BufFilePre_bufs'))
    local buffilepost_bufs = api.nvim_get_var('BufFilePost_bufs')
    eq(1, #buffilepost_bufs)
    eq(oldbuf, buffilepost_bufs[1][1])
    matches('^term://', buffilepost_bufs[1][2])
  end)

  it('double width char does not crash 1-wide terminal #41856', function()
    command('botright vnew')
    local screen = Screen.new(50, 7)
    local chan = api.nvim_open_term(0, {})
    screen:try_resize(25, 7)
    api.nvim_chan_send(chan, 'キ')
    assert_alive()
  end)
end)

describe('on_lines does not emit out-of-bounds line indexes when', function()
  before_each(function()
    clear()
    exec_lua([[
      function _G.register_callback(bufnr)
        _G.cb_error = ''
        vim.api.nvim_buf_attach(bufnr, false, {
          on_lines = function(_, bufnr, _, firstline, _, _)
            local status, msg = pcall(vim.api.nvim_buf_get_offset, bufnr, firstline)
            if not status then
              _G.cb_error = msg
            end
          end
        })
      end
    ]])
  end)

  it('creating a terminal buffer #16394', function()
    command('autocmd TermOpen * ++once call v:lua.register_callback(str2nr(expand("<abuf>")))')
    command('terminal')
    sleep(500)
    eq('', exec_lua([[return _G.cb_error]]))
  end)

  it('deleting a terminal buffer #16394', function()
    command('terminal')
    sleep(500)
    local cb_error = exec_lua([[
      _G.register_callback(0)
      vim.cmd('bdelete!')
      return _G.cb_error
    ]])
    eq('', cb_error)
  end)
end)

describe('terminal input', function()
  local chan --- @type integer

  before_each(function()
    clear()
    chan = exec_lua(function()
      _G.input_data = ''
      return vim.api.nvim_open_term(0, {
        on_input = function(_, _, _, data)
          _G.input_data = _G.input_data .. data
        end,
      })
    end)
    feed('i')
    poke_eventloop()
  end)

  it('<C-Space> is sent as NUL byte', function()
    feed('aaa<C-Space>bbb')
    eq('aaa\0bbb', exec_lua([[return _G.input_data]]))
    -- Alt is an ESC prefix for a simplified control key.
    command('tnoremap <F2> <M-C-a>')
    feed('<F2>')
    eq('aaa\0bbb\027\001', exec_lua([[return _G.input_data]]))
  end)

  -- Neovim feeds <KP0>, <KP1> and the others and <KPPeriod>, which name the keys with Num Lock off
  -- (<kInsert>, <kEnd>, ..., <kDel>); these send Insert, End and the others (#794).
  it('sends normal-mode keypad keys as generated text', function()
    feed('<k0><k1><k3><k5><k7><k9>')
    feed('<kPoint><KPDiv><KPMult><KPMinus><KPPlus><KPComma><KPEquals>')
    eq('013579./*-+,=', exec_lua([[return _G.input_data]]))
  end)

  it('sends super-modified keys', function()
    feed('<D-Left>')
    eq('\027[1;9D', exec_lua([[return _G.input_data]]))

    api.nvim_chan_send(chan, '\027[>1u')
    poke_eventloop()
    feed('<D-w>')
    eq('\027[1;9D\027[119;9u', exec_lua([[return _G.input_data]]))
  end)

  -- While mode 1036 (metaSendsEscape) is off, Alt is still an ESC prefix, as xterm sends it without
  -- eightBitInput, so a held Alt is never lost (#795). In modifyOtherKeys state 1 the mode decides
  -- whether Alt is in the CSI 27 parameter or an ESC prefix.
  it('sends Alt as an ESC prefix while mode 1036 is off #795', function()
    local function input(keys)
      feed(keys)
      return exec_lua(function()
        local data = _G.input_data
        _G.input_data = ''
        return data
      end)
    end
    api.nvim_chan_send(chan, '\027[?1036l')
    poke_eventloop()
    eq(
      '\027a\027A\0271\027 \027ä\027\001\027\027\027\127',
      input('<M-a><M-A><M-1><M-Space><M-ä><M-C-a><M-Esc><M-BS>')
    )
    api.nvim_chan_send(chan, '\027[>4;1m')
    poke_eventloop()
    eq('\027a\027[27;7;49~', input('<M-a><M-C-1>'))
    api.nvim_chan_send(chan, '\027[?1036h')
    poke_eventloop()
    eq('\027a\027\027[27;5;49~', input('<M-a><M-C-1>'))
  end)

  -- Compares the bytes of 421 keys in 9 keyboard modes, and the reply to `CSI ? u`, with
  -- test/functional/fixtures/terminal_keys.txt, recorded from Neovim, where
  -- terminal_keys_nero.txt replaces the rows in which Nero differs from Neovim (#536, #545,
  -- #657, #789, #794). Set NVIM_TEST_RECORD_KEYS to a file name to record the rows of the tested
  -- binary instead.
  it('encodes keys like Neovim in each keyboard mode', function()
    local chars = { 'a', 'A', 'z', '1', ';', '[', '/', 'Space', 'Bslash', 'ä' }
    local char_mods =
      { '', 'S-', 'C-', 'M-', 'D-', 'T-', 'C-S-', 'M-S-', 'M-C-', 'D-S-', 'D-C-', 'D-M-' }
    local specials = {
      'Tab',
      'CR',
      'Esc',
      'BS',
      'Del',
      'Insert',
      'Home',
      'End',
      'PageUp',
      'PageDown',
      'Up',
      'Down',
      'Left',
      'Right',
      'F1',
      'F2',
      'F4',
      'F5',
      'F12',
      'F13',
      'F24',
      'F37',
    }
    local special_mods = { '', 'S-', 'C-', 'M-', 'D-', 'T-', 'C-S-', 'M-C-', 'D-S-' }
    -- Without a mapping, vgetc() turns the first 9 into the characters they type, which Terminal
    -- mode sends unless the program can tell keypad keys apart, as with Kitty flags (#794).
    local keypad = {
      'k0',
      'k5',
      'kPoint',
      'kPlus',
      'kMinus',
      'kMultiply',
      'kDivide',
      'kEqual',
      'kComma',
      'kEnter',
      'kHome',
      'kEnd',
      'kOrigin',
      'kUp',
      'kPageUp',
      'kInsert',
      'kDel',
    }
    local keypad_mods = { '', 'S-', 'C-', 'M-', 'D-', 'C-S-' }
    local modes = {
      { 'legacy', '' },
      { 'DECCKM', '\027[?1h' },
      { 'DECKPAM', '\027=' },
      { 'kitty1', '\027[>1u' },
      { 'kitty3', '\027[>3u' },
      { 'kitty8', '\027[>8u' },
      { 'kitty31', '\027[>31u' },
      { 'mok2', '\027[>4;2m' },
      { 'mok1', '\027[>4;1m' },
    }

    --- @type {key: string, mods: string, char: boolean}[]
    local keys = {}
    local function add(names, mods, char)
      for i, name in ipairs(names) do
        for _, m in ipairs(mods) do
          local key = (m == '' and vim.fn.strchars(name) == 1) and name or ('<' .. m .. name .. '>')
          table.insert(keys, { key = key, mods = m, char = char(i) })
        end
      end
    end
    add(chars, char_mods, function()
      return true
    end)
    add(specials, special_mods, function()
      return false
    end)
    add(keypad, keypad_mods, function(i)
      return i <= 9
    end)

    local function escape(s)
      return (
        s:gsub('[%z\1-\32"\\\127-\255]', function(c)
          return c == '\027' and '\\e' or ('\\x%02x'):format(c:byte())
        end)
      )
    end
    local function take_input()
      return exec_lua(function()
        local data = _G.input_data
        _G.input_data = ''
        return data
      end)
    end

    local rows = {} --- @type string[]
    local mac_no_text = {} --- @type table<integer, true>
    for _, mode in ipairs(modes) do
      clear()
      chan = exec_lua(function()
        _G.input_data = ''
        return vim.api.nvim_open_term(0, {
          on_input = function(_, _, _, data)
            _G.input_data = _G.input_data .. data
          end,
        })
      end)
      feed('i')
      poke_eventloop()
      api.nvim_chan_send(chan, mode[2] .. '\027[?u')
      poke_eventloop()
      table.insert(rows, ('%s flags-query "%s"'):format(mode[1], escape(take_input())))
      for _, k in ipairs(keys) do
        feed(k.key)
        table.insert(rows, ('%s %s "%s"'):format(mode[1], k.key, escape(take_input())))
        -- On macOS, Command (Super) with a character types no text in libghostty-vt's legacy
        -- encoding (key_encode.zig, legacy()), unless an encoding before it applies, such as
        -- Nero's modifyOtherKeys encoding (#789).
        if
          k.char
          and (k.mods == 'D-' or k.mods == 'D-S-')
          and not mode[1]:find('^kitty')
          and not mode[1]:find('^mok')
        then
          mac_no_text[#rows] = true
        end
      end
    end

    local record = os.getenv('NVIM_TEST_RECORD_KEYS')
    if record then
      write_file(record, table.concat(rows, '\n') .. '\n')
      return
    end

    local function read_rows(name)
      local lines = {} --- @type string[]
      for line in assert(io.lines(t.paths.test_source_path .. '/test/functional/fixtures/' .. name)) do
        if line ~= '' and not vim.startswith(line, '#') then
          table.insert(lines, line)
        end
      end
      return lines
    end
    local expected = read_rows('terminal_keys.txt')
    local index = {} --- @type table<string, integer>
    for i, row in ipairs(expected) do
      index[row:match('^%S+ %S+')] = i
    end
    for _, row in ipairs(read_rows('terminal_keys_nero.txt')) do
      local i = assert(index[row:match('^%S+ %S+')], row)
      neq(expected[i], row)
      expected[i] = row
    end
    eq(#expected, #rows)
    local diff = {} --- @type string[]
    for i, row in ipairs(rows) do
      local want = expected[i]
      if is_os('mac') and mac_no_text[i] then
        want = want:gsub('"[^"]*"$', '""')
      end
      if row ~= want then
        table.insert(diff, ('expected %s, got %s'):format(want, row))
      end
    end
    eq({}, diff)
  end)

  -- Keypad Home, End, PageUp, PageDown, Insert, Delete and Begin (Num Lock off) send what Home and
  -- the others send; Neovim sends the digit under them. The other keypad keys send what the key
  -- they type sends, as in Neovim, unless the program can tell keypad keys apart: with Kitty flags,
  -- win32-input-mode records, or the application keypad while mode 1035 is off (#794).
  it('sends the keypad key that was pressed #794', function()
    local function input(keys)
      feed(keys)
      return exec_lua(function()
        local data = _G.input_data
        _G.input_data = ''
        return data
      end)
    end
    local function send(data)
      api.nvim_chan_send(chan, data)
      poke_eventloop()
    end

    local nav = '<kHome><kEnd><kPageUp><kPageDown><kInsert><kDel><kOrigin><C-kHome><S-kEnd>'
    local nav_bytes = '\027[H\027[F\027[5~\027[6~\027[2~\027[3~\027[E\027[1;5H\027[1;2F'
    eq(nav_bytes, input(nav))
    eq('\r1+\027[A\027\r', input('<kEnter><k1><kPlus><kUp><M-kEnter>'))
    send('\027[>4;2m')
    eq(nav_bytes, input(nav))
    eq('\r\027[27;2;13~', input('<kEnter><S-kEnter>'))
    send('\027[>4;0m')

    -- The application keypad, with mode 1035 on as by default, then off. With 1035 on, Alt still
    -- adds ESC, as with the main keys.
    send('\027=')
    eq('\r1\027[H\027\r\0271', input('<kEnter><k1><kHome><M-kEnter><M-k1>'))
    send('\027[?1035l')
    eq(
      '\027OM\027Oq\027Ok\027O2M\027O5q\027[A\027[H\027[E',
      input('<kEnter><k1><kPlus><S-kEnter><C-k1><kUp><kHome><kOrigin>')
    )
    send('\027[?1h')
    eq('\027OH\027OE\027OA', input('<kHome><kOrigin><kUp>'))
    send('\027[?1l\027>')
    eq('\r1', input('<kEnter><k1>'))
    send('\027[?1035h')

    send('\027[>1u')
    eq(
      '\027[57414u1\027[57400;5u\027[57423u\027[E\027[1;5E\027[57419u\r',
      input('<kEnter><k1><C-k1><kHome><kOrigin><C-kOrigin><kUp><CR>')
    )
    -- A mapping sends the key it maps to.
    command('tnoremap <kEnter> <CR>')
    command('tnoremap <F2> <kEnter>')
    eq('\r\027[57414u', input('<kEnter><F2>'))
    command('tunmap <kEnter>')
    command('tunmap <F2>')
    send('\027[<u')

    -- The press and release records of a key.
    local function key(vk, sc, uc, cs)
      return ('\027[%d;%d;%d;1;%d;1_\027[%d;%d;%d;0;%d;1_'):format(vk, sc, uc, cs, vk, sc, uc, cs)
    end
    command('let b:terminal_win32_input = v:true')
    send('\027[?9001h')
    eq(
      key(36, 71, 0, 0) .. key(46, 83, 0, 8) .. key(97, 79, 49, 32) .. key(13, 28, 13, 256),
      input('<kHome><C-kDel><k1><kEnter>')
    )
  end)

  -- Neovim sends these keys as their text, without modifiers, and Alt+Shift+a without Shift
  -- (#536).
  it('reports the modifiers of keys without a Kitty table entry', function()
    api.nvim_chan_send(chan, '\027[>1u')
    poke_eventloop()
    feed('<C-;><C-Space><M-S-a><M-ä>')
    eq('\027[59;5u\027[32;5u\027[97;4u\027[228;3u', exec_lua([[return _G.input_data]]))
  end)

  -- Vim folds Shift into an uppercase letter, and Neovim sends the letter without Shift, so that
  -- with "report all keys" a program receives `a` for `A` (#545).
  it('reports Shift for an uppercase letter in Kitty mode #545', function()
    local function input(keys)
      feed(keys)
      return exec_lua(function()
        local data = _G.input_data
        _G.input_data = ''
        return data
      end)
    end
    local function send(data)
      api.nvim_chan_send(chan, data)
      poke_eventloop()
    end

    eq('A', input('A'))
    -- modifyOtherKeys 2 sends a letter with Shift as the letter, as xterm does (#789).
    send('\027[>4;2m')
    eq('A', input('A'))
    send('\027[>1u')
    eq('AZ', input('A<S-z>'))
    eq('\027[97;10u', input('<D-A>'))
    send('\027[>8u')
    eq('\027[97;2u\027[122;2u\027[97u', input('A<S-z>a'))
    send('\027[>31u')
    eq('\027[97:65;2;65u', input('<S-a>'))
  end)

  -- Neovim sends `CSI 27` sequences for these keys without a request, which shells type as text
  -- and Windows consoles drop. Until the program requests modifyOtherKeys or Kitty flags, Nero
  -- sends what Neovim 0.13.0 sent (#657).
  it('sends Enter, Tab and Esc with modifiers as plain keys until asked #657', function()
    local function input(keys)
      feed(keys)
      return exec_lua(function()
        local data = _G.input_data
        _G.input_data = ''
        return data
      end)
    end
    local function send(data)
      api.nvim_chan_send(chan, data)
      poke_eventloop()
    end

    local keys = table.concat({
      '<S-CR><C-CR><C-S-CR><M-C-CR><D-CR><S-kEnter><C-kEnter>',
      '<C-Tab><C-S-Tab><M-C-Tab><M-S-Tab><M-C-S-Tab><D-Tab><D-S-Tab>',
      '<S-Esc><C-Esc><M-C-Esc><D-Esc>',
    })
    local plain = table.concat({
      '\r\r\r\027\r\r\r\r',
      '\t\027[1;6Z\027\t\027[1;4Z\027[1;8Z\t\027[Z',
      '\027\027\027\027\027',
    })
    eq(plain, input(keys))
    -- The plain keys are unchanged.
    eq('\r\027\r\t\027\t\027[Z\027\027\027', input('<CR><M-CR><Tab><M-Tab><S-Tab><Esc><M-Esc>'))

    -- A request selects xterm's sequences (#789). In level 1, xterm sends Esc with Ctrl as ESC, as
    -- for other keys that send a control character.
    send('\027[>4;1m')
    eq('\027[27;2;13~\027[27;5;9~\027\027[Z', input('<S-CR><C-Tab><C-Esc><S-Tab>'))
    send('\027[>4m')
    eq(plain, input(keys))
    send('\027[>4;2m')
    eq(
      '\027[27;2;13~\027[27;3;13~\027[Z\027[27;6;9~\027[27;5;27~',
      input('<S-CR><M-CR><S-Tab><C-S-Tab><C-Esc>')
    )
    send('\027[>4;0m')
    eq(plain, input(keys))
    send('\027[>1u')
    eq('\027[13;2u\027[9;5u\027[27;5u', input('<S-CR><C-Tab><C-Esc>'))
    send('\027[<u')
    eq(plain, input(keys))
    send('\027[>4;1m\027[!p')
    eq(plain, input(keys))
    send('\027[>4;1m\027c')
    eq(plain, input(keys))
  end)

  -- XTQMODKEYS and DECRQSS report the modifyOtherKeys state that the keys use, as xterm does.
  -- Neovim reports 1 without a request, where Nero's keys differ from state 1 (#657).
  it('reports modifyOtherKeys 0 until the program requests it #788', function()
    --- Sends `data`, then XTQMODKEYS, DECRQSS and DSR, and returns the replies before DSR's.
    local function replies(data)
      api.nvim_chan_send(chan, data .. '\027[?4m\027P$q>4m\027\\\027[5n')
      local got
      retry(nil, nil, function()
        got = exec_lua('return _G.input_data')
        eq('\027[0n', got:sub(-4))
      end)
      exec_lua('_G.input_data = ""')
      return got:sub(1, -5)
    end
    local function report(value)
      return ('\027[>4;%dm\027P1$r>4;%dm\027\\'):format(value, value)
    end

    eq(report(0), replies(''))
    eq(report(1), replies('\027[>4;1m'))
    eq(report(2), replies('\027[>4;2m'))
    eq(report(0), replies('\027[>4m'))
    eq(report(1), replies('\027[>4;1m'))
    eq(report(0), replies('\027[>4;0m'))
    eq(report(1), replies('\027[>4;1m'))
    eq(report(0), replies('\027[>m'))
    eq(report(0), replies('\027[>4;2m\027[!p'))
    eq(report(0), replies('\027[>4;1m\027c'))
  end)

  -- XTMODKEYS and `CSI > Ps n` change only the resource they name, as in xterm. Nero implements
  -- only modifyOtherKeys (4); Neovim turns it off for resources 0 to 2 and for every
  -- `CSI > Ps n` (#786).
  it('keeps modifyOtherKeys when the program sets another key resource #786', function()
    local function input(data, keys)
      api.nvim_chan_send(chan, data .. '\027[5n')
      retry(nil, nil, function()
        eq('\027[0n', exec_lua('return _G.input_data'))
      end)
      exec_lua('_G.input_data = ""')
      feed(keys)
      return exec_lua(function()
        local data = _G.input_data
        _G.input_data = ''
        return data
      end)
    end

    eq('\027[27;5;97~', input('\027[>4;2m', '<C-a>'))
    for _, seq in ipairs({ '\027[>0;1m', '\027[>1;2m', '\027[>2;1m', '\027[>2m', '\027[>3;1m' }) do
      eq('\027[27;5;97~', input(seq, '<C-a>'), vim.inspect(seq))
    end
    for _, seq in ipairs({ '\027[>n', '\027[>0n', '\027[>1n', '\027[>2n' }) do
      eq('\027[27;5;97~', input(seq, '<C-a>'), vim.inspect(seq))
    end
    eq('\001', input('\027[>4n', '<C-a>'))
    eq('\027[27;2;13~', input('\027[>4;1m\027[>1;2m\027[>n', '<S-CR>'))
    eq('\r', input('\027[>4;1n', '<S-CR>'))
  end)

  -- modifyOtherKeys 3 (xterm patch 398) sends ordinary keys without modifiers as `CSI 27`
  -- sequences too. Neovim resets modifyOtherKeys for `CSI > 4;3 m` (#787).
  it('sends keys without modifiers as CSI 27 sequences in modifyOtherKeys 3 #787', function()
    --- Sends `data` and DSR, and returns the replies before DSR's.
    local function send(data)
      api.nvim_chan_send(chan, data .. '\027[5n')
      local got
      retry(nil, nil, function()
        got = exec_lua('return _G.input_data')
        eq('\027[0n', got:sub(-4))
      end)
      exec_lua('_G.input_data = ""')
      return got:sub(1, -5)
    end
    local function input(keys)
      feed(keys)
      return exec_lua(function()
        local data = _G.input_data
        _G.input_data = ''
        return data
      end)
    end

    eq('\027[>4;3m\027P1$r>4;3m\027\\', send('\027[>4;3m\027[?4m\027P$q>4m\027\\'))
    eq(
      table.concat({
        '\027[27;1;97~\027[27;5;97~\027[27;3;97~\027[27;1;97~\027[27;1;32~',
        '\027[27;1;13~\027[27;1;9~\027[27;2;9~\027[27;1;27~\027[27;1;127~\027[27;5;8~',
      }),
      input('a<C-a><M-a><D-a><Space><CR><Tab><S-Tab><Esc><BS><C-BS>')
    )
    -- Keys that aren't ordinary keep their sequences.
    eq('\027[A\027[1;2A\027[3~', input('<Up><S-Up><Del>'))
    -- xterm's manual defines states 0 to 3, and xterm 414 ignores a larger value.
    eq('\027[>4;3m', send('\027[>4;4m\027[?4m'))
    eq('\027[27;1;97~', input('a'))
    eq('\027[>4;0m', send('\027[>4;0m\027[?4m'))
    eq('a\r', input('a<CR>'))
  end)

  -- xterm patch 398 lets a program name modifiers that modifyOtherKeys ignores
  -- (`CSI > 4 ; Pv : Pm m`): an ordinary key with one of them alone sends what it sends without a
  -- request, and a masked Shift doesn't select the character. Neovim ignores the request (#775).
  it('ignores the modifiers that the program masks in modifyOtherKeys #775', function()
    --- Sends `data` and DSR, and returns the replies before DSR's.
    local function send(data)
      api.nvim_chan_send(chan, data .. '\027[5n')
      local got
      retry(nil, nil, function()
        got = exec_lua('return _G.input_data')
        eq('\027[0n', got:sub(-4))
      end)
      exec_lua('_G.input_data = ""')
      return got:sub(1, -5)
    end
    local function input(keys)
      feed(keys)
      return exec_lua(function()
        local data = _G.input_data
        _G.input_data = ''
        return data
      end)
    end

    eq('\027[>4;2:1m\027P1$r>4;2:1m\027\\', send('\027[>4;2:1m\027[?4m\027P$q>4m\027\\'))
    eq(
      '\r \027\027[27;5;97~\027[27;6;97~\027[27;4;97~\027[27;2;127~',
      input('<S-CR><S-Space><S-Esc><C-a><C-S-a><M-A><S-BS>')
    )
    eq('\027[>4;2:4m', send('\027[>4;2:4m\027[?4m'))
    eq('\001\t \027[27;6;65~', input('<C-a><C-Tab><C-Space><C-S-a>'))
    -- A request without a mask clears it.
    eq('\027[>4;2m', send('\027[>4;2m\027[?4m'))
    eq('\027[27;2;13~\027[27;5;97~', input('<S-CR><C-a>'))
  end)

  -- Neovim sends CR alone (#543). As in xterm and the Ghostty app, every CR that a key sends
  -- becomes CR LF while LNM is on; pasted text is unchanged.
  it('sends CR LF for each CR of a key while LNM is on', function()
    local function input(keys)
      feed(keys)
      return exec_lua(function()
        local data = _G.input_data
        _G.input_data = ''
        return data
      end)
    end
    local function send(data)
      api.nvim_chan_send(chan, data)
      poke_eventloop()
    end

    send('\027[20h')
    eq('\r\n', input('<CR>'))
    eq('\027\r\n', input('<M-CR>'))
    -- Keypad Enter sends what Enter sends, until the program can tell keypad keys apart (#794).
    eq('\r\n', input('<kEnter>'))
    -- Until the program asks for modifyOtherKeys, Shift+Return sends CR (#657).
    eq('\r\n', input('<S-CR>'))
    fn.setreg('a', 'x\ry', 'c')
    eq('x\ry', input('<C-\\><C-N>"api'))
    send('\027[>4;1m')
    eq('\027[27;2;13~', input('<S-CR>'))
    send('\027[>4m\027[>1u')
    eq('\r\n', input('<CR>'))
    eq('\027[13;2u', input('<S-CR>'))
    send('\027[>8u')
    eq('\027[13u', input('<CR>'))
    send('\027[<u\027[20l')
    eq('\r', input('<CR>'))
  end)

  -- Neovim ignores mode 9001. Nero sends win32-input-mode key records while the program sets the
  -- mode, b:terminal_win32_input is true and no Kitty flags are set (#650).
  it('sends win32-input-mode key records where b:terminal_win32_input is set #650', function()
    local function input(keys)
      feed(keys)
      return exec_lua(function()
        local data = _G.input_data
        _G.input_data = ''
        return data
      end)
    end
    local function send(data)
      api.nvim_chan_send(chan, data)
      poke_eventloop()
    end
    -- The press and release records of a key.
    local function key(vk, sc, uc, cs)
      return ('\027[%d;%d;%d;1;%d;1_\027[%d;%d;%d;0;%d;1_'):format(vk, sc, uc, cs, vk, sc, uc, cs)
    end

    local keys = '<CR><S-CR><C-CR><Tab><S-Tab><Esc><M-C-?><C-Space>aA<F5><C-Left><S-Up><M-Right>'
    local plain = '\r\r\r\t\027[Z\027\027\127\0aA\027[15~\027[1;5D\027[1;2A\027[1;3C'
    local records = table.concat({
      key(13, 28, 13, 0),
      key(13, 28, 13, 16),
      key(13, 28, 10, 8),
      key(9, 15, 9, 0),
      key(9, 15, 9, 16),
      key(27, 1, 27, 0),
      key(191, 53, 0, 26),
      key(32, 57, 32, 8),
      key(65, 30, 97, 0),
      key(65, 30, 65, 16),
      key(116, 63, 0, 0),
      key(37, 75, 0, 264),
      key(38, 72, 0, 272),
      -- Alt drops the character from a release, as in Windows.
      '\027[39;77;0;1;258;1_\027[39;77;0;0;258;1_',
    })

    -- Off by default, also after the program sets the mode.
    eq(plain, input(keys))
    send('\027[?9001h')
    eq(plain, input(keys))
    command('let b:terminal_win32_input = 0')
    eq(plain, input(keys))
    command('let b:terminal_win32_input = v:false')
    eq(plain, input(keys))
    command('let b:terminal_win32_input = "1"')
    eq(plain, input(keys))

    command('let b:terminal_win32_input = 1')
    eq(records, input(keys))
    api.nvim_buf_set_var(0, 'terminal_win32_input', true)
    eq(records, input(keys))
    -- A control character, as from a mapping, is Ctrl with the key that Vim names it by.
    command('tnoremap <F2> <M-C-a>')
    eq(key(65, 30, 1, 8) .. key(65, 30, 0, 10), input('<C-a><F2>'))
    -- Text that no US key types is sent as it is.
    eq('ä😀', input('ä😀'))

    -- The program must keep the mode set.
    send('\027[?9001l')
    eq(plain, input(keys))
    send('\027[?9001h\027[!p')
    eq(records, input(keys))
    send('\027c')
    eq(plain, input(keys))
    -- Kitty flags take precedence.
    send('\027[?9001h\027[>1u')
    eq('\027[13;2u\027[1;5D\027[97;5u\027\001', input('<S-CR><C-Left><C-a><F2>'))
    send('\027[<u')
    eq(records, input(keys))

    command('unlet b:terminal_win32_input')
    eq(plain, input(keys))
  end)

  -- Without win32-input-mode records, ConPTY reads the bytes sent for <S-CR> and <C-CR> as a
  -- plain Enter, and the byte sent for <C-Space> as Ctrl+Shift+2.
  it('lets a console program read the modifiers of keys #650', function()
    skip(not is_os('win'), 'only ConPTY sets win32-input-mode')
    clear()
    local script = table.concat({
      '[Console]::TreatControlCAsInput = $true',
      "[Console]::Out.WriteLine('READY')",
      'while ($true) {',
      '  $k = [Console]::ReadKey($true)',
      "  [Console]::Out.WriteLine(('KEY {0} {1}' -f $k.Key, ($k.Modifiers -replace ', ', '+')))",
      '}',
    }, '\n')
    command('let b:terminal_win32_input = v:true')
    fn.jobstart({
      'powershell.exe',
      '-NoLogo',
      '-NoProfile',
      '-NonInteractive',
      '-EncodedCommand',
      vim.base64.encode((script:gsub('.', '%0\0'))),
    }, { term = true })
    local function keys_read()
      local res = {}
      for _, line in ipairs(api.nvim_buf_get_lines(0, 0, -1, false)) do
        res[#res + 1] = line:match('^KEY .*%S')
      end
      return res
    end
    retry(nil, 30000, function()
      neq(nil, table.concat(api.nvim_buf_get_lines(0, 0, -1, false), '\n'):find('READY'))
    end)
    feed('i')
    local want = {}
    for _, case in ipairs({
      { '<S-CR>', 'KEY Enter Shift' },
      { '<C-CR>', 'KEY Enter Control' },
      { '<CR>', 'KEY Enter 0' },
      { '<C-Space>', 'KEY Spacebar Control' },
      -- Keypad Home with Num Lock off is Home, and keypad 1 with Num Lock on is NumPad1 (#794).
      { '<kHome>', 'KEY Home 0' },
      { '<k1>', 'KEY NumPad1 0' },
    }) do
      feed(case[1])
      want[#want + 1] = case[2]
      retry(nil, 10000, function()
        eq(want, keys_read())
      end)
    end
  end)

  it('sends 7-bit controls after S8C1T #544', function()
    local function take()
      return exec_lua(function()
        local data = _G.input_data
        _G.input_data = ''
        return data
      end)
    end
    local function input(keys)
      feed(keys)
      return take()
    end
    local function reply(data)
      api.nvim_chan_send(chan, data)
      poke_eventloop()
      return take()
    end

    feed([[<C-\><C-N>]])
    eq('', reply('\027 G\027[?2004h\027[?1004h'))
    eq('\027[I', input('i'))
    eq('\027[A\027OP\027[3~', input('<Up><F1><Del>'))
    api.nvim_paste('x', false, -1)
    eq('\027[200~x\027[201~', take())
    eq('\027[O', input([[<C-\><C-N>]]))
    eq('\027[0n', reply('\027[5n'))
    eq('\027P1$r1 q\027\\', reply('\027P$q q\027\\'))
    eq('\027[?1;2$y', reply('\027[?1$p'))
  end)

  -- DA1, DA2 and DA3 answer a request, without a parameter or with 0, as Neovim does. Another
  -- parameter identifies the sender (ECMA-48 8.3.24) and gets no reply, as in xterm; Neovim
  -- answers it. DECID, the obsolete form of DA1, answers as DA1 (#766).
  it('answers device attribute requests and DECID #766', function()
    --- Sends `data` and DSR, and returns the replies before DSR's.
    local function replies(data)
      api.nvim_chan_send(chan, data .. '\027[5n')
      local got
      retry(nil, nil, function()
        got = exec_lua('return _G.input_data')
        eq('\027[0n', got:sub(-4))
      end)
      exec_lua('_G.input_data = ""')
      return got:sub(1, -5)
    end

    local da1 = '\027[?62;22;52c'
    local da2 = '\027[>1;10;0c'
    local da3 = '\027P!|00000000\027\\'
    for _, case in ipairs({
      { '\027[c', da1 },
      { '\027[0c', da1 },
      { '\027[1c', '' },
      { '\027[>c', da2 },
      { '\027[>0c', da2 },
      { '\027[>1c', '' },
      { '\027[=c', da3 },
      { '\027[=0c', da3 },
      { '\027[=1c', '' },
      { '\027Z', da1 },
    }) do
      eq(case[2], replies(case[1]), vim.inspect(case[1]))
    end
  end)

  -- XTVERSION names Nero's own emulator, with the version that `:version` shows, without its `v`.
  -- Neovim answers `libghostty` (#768).
  it('answers XTVERSION with its name and version #768', function()
    local name, version = n.exec_capture('version'):match('(%S+) v(%S+)')
    api.nvim_chan_send(chan, '\027[>q\027[5n')
    retry(nil, nil, function()
      eq(('\027P>|%s(%s)\027\\\027[0n'):format(name, version), exec_lua('return _G.input_data'))
    end)
  end)

  -- ctlseqs defines XTVERSION only with the parameter 0, and xterm answers only that. Another
  -- parameter gets no reply; Neovim answers any parameter (#805).
  it('answers XTVERSION only without a parameter or with 0 #805', function()
    --- Sends `data` and DSR, and returns the replies before DSR's.
    local function replies(data)
      api.nvim_chan_send(chan, data .. '\027[5n')
      local got
      retry(nil, nil, function()
        got = exec_lua('return _G.input_data')
        eq('\027[0n', got:sub(-4))
      end)
      exec_lua('_G.input_data = ""')
      return got:sub(1, -5)
    end

    local name, version = n.exec_capture('version'):match('(%S+) v(%S+)')
    local reply = ('\027P>|%s(%s)\027\\'):format(name, version)
    for _, case in ipairs({
      { '\027[>q', reply },
      { '\027[>0q', reply },
      { '\027[>1q', '' },
      { '\027[>2q', '' },
    }) do
      eq(case[2], replies(case[1]), vim.inspect(case[1]))
    end
  end)

  -- DECRQSS answers DECSCA and DECSLRM, which the VT510 manual lists among its settings. DECSCA
  -- reports an unprotected pen as 0, its default, as xterm does, and DECSLRM reports the margins
  -- whether or not DECLRMM is set. Neovim answers `DCS 0 $ r ST` for DECSCA, and for DECSLRM
  -- while DECLRMM is reset (#769).
  it('answers DECRQSS for DECSCA and DECSLRM #769', function()
    --- Sends `data` and DSR, and returns the replies before DSR's.
    local function replies(data)
      api.nvim_chan_send(chan, data .. '\027[5n')
      local got
      retry(nil, nil, function()
        got = exec_lua('return _G.input_data')
        eq('\027[0n', got:sub(-4))
      end)
      exec_lua('_G.input_data = ""')
      return got:sub(1, -5)
    end

    local decsca = '\027P$q"q\027\\'
    local decslrm = '\027P$qs\027\\'
    for _, case in ipairs({
      { decsca, '\027P1$r0"q\027\\' },
      { '\027[1"q' .. decsca, '\027P1$r1"q\027\\' },
      { '\027[2"q' .. decsca, '\027P1$r0"q\027\\' },
      { '\027[1"q\027["q' .. decsca, '\027P1$r0"q\027\\' },
      { decslrm, '\027P1$r1;80s\027\\' },
      { '\027[?69h\027[5;10s' .. decslrm, '\027P1$r5;10s\027\\' },
      { '\027[?69l' .. decslrm, '\027P1$r1;80s\027\\' },
    }) do
      eq(case[2], replies(case[1]), vim.inspect(case[1]))
    end
  end)

  -- DEC's reports about hardware and features that Nero doesn't have, as DEC STD 070 and the
  -- VT510 manual define them, and DECXCPR with the page, which is always 1. Neovim answers the
  -- UDK request with `?21n` (locked) and the locator request with `?50n` (locator ready) (#767).
  it('answers DEC device status requests #767', function()
    --- Sends `data` and DSR, and returns the replies before DSR's.
    local function replies(data)
      api.nvim_chan_send(chan, data .. '\027[5n')
      local got
      retry(nil, nil, function()
        got = exec_lua('return _G.input_data')
        eq('\027[0n', got:sub(-4))
      end)
      exec_lua('_G.input_data = ""')
      return got:sub(1, -5)
    end

    for _, case in ipairs({
      { '\027[?6n', '\027[?1;1;1R' },
      { '\027[?15n', '\027[?13n' },
      { '\027[?25n', '\027[?23n' },
      { '\027[?26n', '\027[?27;0n' },
      { '\027[?55n', '\027[?53n' },
      { '\027[?56n', '\027[?57;0n' },
      { '\027[?62n', '\027[0*{' },
      { '\027[?63;1n', '\027P1!~0000\027\\' },
      { '\027[?75n', '\027[?70n' },
      { '\027[?85n', '\027[?83n' },
      { '\027[15n', '' },
    }) do
      eq(case[2], replies(case[1]), vim.inspect(case[1]))
    end
  end)

  describe('OSC 10, 11 and 12 #770', function()
    --- Waits for the reply to DSR, which the terminal sends after the replies to what came before
    --- it, and returns those replies.
    local function received()
      local got
      retry(nil, nil, function()
        got = exec_lua('return _G.input_data')
        eq('\027[0n', got:sub(-4))
      end)
      exec_lua('_G.input_data = ""')
      return got:sub(1, -5)
    end

    --- Sends `data` and DSR to the terminal of channel `term`, by default `chan`'s, and returns the
    --- replies before DSR's.
    local function replies(data, term)
      api.nvim_chan_send(term or chan, data .. '\027[5n')
      return received()
    end

    --- The replies to OSC 10, 11 and 12 queries that report `fg`, `bg` and `cursor`, each a
    --- color in `rrggbb` form.
    local function colors(fg, bg, cursor)
      local function rgb(c)
        return ('rgb:%s/%s/%s'):format(c:sub(1, 2):rep(2), c:sub(3, 4):rep(2), c:sub(5, 6):rep(2))
      end
      return ('\027]10;%s\027\\\027]11;%s\027\\\027]12;%s\007'):format(
        rgb(fg),
        rgb(bg),
        rgb(cursor)
      )
    end
    local query = '\027]10;?\027\\\027]11;?\027\\\027]12;?\007'

    -- The editor's colors, as in Neovim master: Normal's with 'termguicolors', otherwise black on
    -- white with 'background' light (the tests' default) or white on black, and the cursor in the
    -- background color of the group of the 'guicursor' t: entry, or in the foreground color
    -- without one.
    it("report the editor's colors", function()
      eq(colors('000000', 'ffffff', '000000'), replies(query))
      command('set background=dark')
      eq(colors('ffffff', '000000', 'ffffff'), replies(query))
      command('set termguicolors')
      command('highlight Normal guifg=#102030 guibg=#405060')
      eq(colors('102030', '405060', '102030'), replies(query))
      command('highlight TermCursor gui=NONE guibg=#abcdef')
      eq(colors('102030', '405060', 'abcdef'), replies(query))
      command('highlight TermCursor blend=100')
      eq(colors('102030', '405060', '102030'), replies(query))
      command('highlight TermCursor blend=0 gui=reverse')
      eq(colors('102030', '405060', '102030'), replies(query))
      command('highlight TermCursor gui=NONE')
      command('set guicursor=')
      eq(colors('102030', '405060', '102030'), replies(query))
      command('set guicursor=n:block,t:ver25-Foo')
      command('highlight Foo guibg=#fedcba')
      eq(colors('102030', '405060', 'fedcba'), replies(query))
      command('set guicursor&')
      eq(colors('102030', '405060', 'abcdef'), replies(query))
      command('set notermguicolors')
      eq(colors('ffffff', '000000', 'abcdef'), replies(query))
      -- 'background' decides them then, also with a color scheme loaded, which :set background
      -- loads again instead of setting the default groups: this one sets neither Normal nor the
      -- cursor's group.
      exec_lua(function()
        local dir = vim.fn.tempname()
        vim.fn.mkdir(dir .. '/colors', 'p')
        vim.fn.writefile({ "let g:colors_name = 'Xbg'" }, dir .. '/colors/Xbg.vim')
        vim.opt.runtimepath:prepend(dir)
      end)
      command('colorscheme Xbg')
      command('set background=light')
      eq(colors('000000', 'ffffff', 'abcdef'), replies(query))
      command('set background=dark')
      eq(colors('ffffff', '000000', 'abcdef'), replies(query))
      command('set termguicolors')
      api.nvim_set_hl(0, 'Normal', { fg = '#0a0b0c', bg = '#0d0e0f' })
      eq(colors('0a0b0c', '0d0e0f', 'abcdef'), replies(query))
      command('highlight clear')
      eq(colors('e0e2ea', '14161b', 'e0e2ea'), replies(query))
    end)

    -- A program's colors are reported, also after RIS and DECSTR, until OSC 110, 111 or 112, and
    -- each value of a list applies to the next color, as in Neovim master.
    it("report the program's colors", function()
      eq('', replies('\027]10;#112233\027\\\027]12;rgb:44/55/66\007'))
      eq(colors('112233', 'ffffff', '445566'), replies(query))
      eq('', replies('\027c\027[!p'))
      eq(colors('112233', 'ffffff', '445566'), replies(query))
      eq('', replies('\027]112\027\\'))
      eq(colors('112233', 'ffffff', '112233'), replies(query))
      command('set background=dark')
      eq(colors('112233', '000000', '112233'), replies(query))
      eq('', replies('\027]110\027\\'))
      eq(colors('ffffff', '000000', 'ffffff'), replies(query))
      eq(
        '\027]11;rgb:0000/0000/0000\007\027]12;rgb:ffff/0000/0000\007',
        replies('\027]11;?;red\007\027]12;?\007')
      )
      eq('\027]10;rgb:ffff/ffff/ffff\027\\', replies('\027]10;?;bogus;?\027\\'))
    end)

    -- A new terminal reports the colors, also those that TermOpen sets, as in Neovim master.
    it('report the colors in a new terminal, also those that TermOpen sets', function()
      local function open_term()
        return exec_lua(function()
          return vim.api.nvim_open_term(vim.api.nvim_create_buf(true, false), {
            on_input = function(_, _, _, data)
              _G.input_data = _G.input_data .. data
            end,
          })
        end)
      end
      eq(colors('000000', 'ffffff', '000000'), replies(query, open_term()))
      command('highlight Foo gui=NONE guibg=#fedcba')
      command('autocmd TermOpen * ++once highlight! link TermCursor Foo')
      eq(colors('000000', 'ffffff', 'fedcba'), replies(query, open_term()))
      -- Also a highlight namespace that TermOpen selects (#806, #1008).
      exec_lua(function()
        local ns = vim.api.nvim_create_namespace('termopen')
        vim.api.nvim_set_hl(ns, 'TermCursor', { bg = '#123456' })
        vim.api.nvim_create_autocmd('TermOpen', {
          once = true,
          callback = function()
            vim.api.nvim_set_hl_ns(ns)
          end,
        })
      end)
      eq(colors('000000', 'ffffff', '123456'), replies(query, open_term()))
    end)

    -- The cursor color follows the group that the 'guicursor' t: entry's group links to. Neovim
    -- master doesn't update it for a link made with :highlight, or a change to a linked group
    -- (#804).
    it('report the color of a linked cursor group #804', function()
      command('highlight Foo gui=NONE guibg=#fedcba')
      command('highlight! link TermCursor Foo')
      eq(colors('000000', 'ffffff', 'fedcba'), replies(query))
      command('highlight Foo guibg=#111111')
      eq(colors('000000', 'ffffff', '111111'), replies(query))
      api.nvim_set_hl(0, 'Bar', { bg = '#222222' })
      api.nvim_set_hl(0, 'TermCursor', { link = 'Bar' })
      eq(colors('000000', 'ffffff', '222222'), replies(query))
      api.nvim_set_hl(0, 'Bar', { bg = '#333333' })
      eq(colors('000000', 'ffffff', '333333'), replies(query))
      -- A linked group whose color is Normal's changes with Normal.
      command('highlight Bar guibg=fg')
      command('highlight Normal guifg=#445566')
      eq(colors('000000', 'ffffff', '445566'), replies(query))
      api.nvim_set_hl(0, 'Normal', { fg = '#556677' })
      eq(colors('000000', 'ffffff', '556677'), replies(query))
    end)

    -- The cursor color is its group's in the highlight namespace that nvim_set_hl_ns() selects,
    -- the color that UIs draw the cursor in. Neovim master keeps the color of the last change to
    -- the cursor's group itself, looked up in the namespace that was active then (#1008).
    it('report the cursor color of the selected highlight namespace #1008', function()
      local screen = Screen.new(50, 7)
      command('highlight TermCursor gui=NONE guibg=#303030')
      local ns = api.nvim_create_namespace('cursor')
      api.nvim_set_hl(ns, 'TermCursor', { bg = '#a3a3a3' })
      --- Expects OSC 12 to report `cursor`, and UIs to draw the Terminal-mode cursor in it.
      local function expect(cursor, unchanged)
        eq(colors('000000', 'ffffff', cursor), replies(query))
        screen:expect({
          condition = function()
            local drawn
            for _, m in ipairs(screen._mode_info) do
              if m.name == 'terminal' then
                drawn = m.attr.background
              end
            end
            eq(tonumber(cursor, 16), drawn)
          end,
          unchanged = unchanged,
        })
      end
      expect('303030')
      api.nvim_set_hl_ns(ns)
      expect('a3a3a3')
      command('highlight TermCursor guibg=#404040')
      expect('a3a3a3', true)
      api.nvim_set_hl(ns, 'TermCursor', { bg = '#c3c3c3' })
      expect('c3c3c3')
      api.nvim_set_hl_ns(0)
      expect('404040')
      -- A link of the cursor's group, and a change to the linked group (#804).
      command('highlight Foo gui=NONE guibg=#111111')
      command('highlight! link TermCursor Foo')
      expect('111111')
      command('highlight Foo guibg=#222222')
      expect('222222')
      -- A window's namespace doesn't change it.
      api.nvim_win_set_hl_ns(0, ns)
      command('highlight Foo guibg=#606060')
      expect('606060')
      -- Nor a change made while the window is drawn in its namespace, here by a decoration
      -- provider.
      exec_lua(function()
        local done = false
        vim.api.nvim_set_decoration_provider(vim.api.nvim_create_namespace('provider'), {
          on_line = function()
            if not done then
              done = true
              vim.api.nvim_set_hl(0, 'Foo', { bg = '#707070' })
            end
          end,
        })
      end)
      command('redraw!')
      expect('707070')
    end)

    -- The cursor color of the selected highlight namespace survives the renumbering of the
    -- attributes, here when the first UI with ext_hlstate attaches (#1009).
    it('report the cursor color of the selected namespace after a renumbering #1009', function()
      local ns = api.nvim_create_namespace('cursor')
      api.nvim_set_hl(ns, 'TermCursor', { bg = '#a3a3a3' })
      api.nvim_set_hl_ns(ns)
      eq(colors('000000', 'ffffff', 'a3a3a3'), replies(query))
      Screen.new(50, 7, { ext_hlstate = true })
      eq(colors('000000', 'ffffff', 'a3a3a3'), replies(query))
    end)

    --- The foreground and background, in `rrggbb` form, that `screen` draws the cell at `row` and
    --- `col` in.
    local function drawn(screen, row, col)
      local cell = screen._grids[1].rows[row + 1][col + 1]
      local attrs = (screen._attr_table[cell.hl_id] or {})[1] or {}
      local fg = attrs.foreground or screen.default_colors.rgb_fg
      local bg = attrs.background or screen.default_colors.rgb_bg
      if attrs.reverse then
        fg, bg = bg, fg
      end
      return ('%06x'):format(fg), ('%06x'):format(bg)
    end

    -- With 'termguicolors', OSC 10 and 11 report the colors that the screen draws the terminal's
    -- window in: its Normal, or NormalFloat in a float, with its 'winhighlight' and highlight
    -- namespace, and Normal's where its group sets none. Neovim master reports the global Normal's
    -- (#806).
    it("report the colors of the terminal's window #806", function()
      feed([[<C-\><C-N>]])
      local screen = Screen.new(50, 10)
      command('set termguicolors')
      command('highlight Normal guifg=#101010 guibg=#202020')
      command('highlight NormalFloat guifg=#c1c1c1 guibg=#c2c2c2')
      --- Expects the screen to draw the cell at `row` and `col` in `fg` on `bg`, and OSC 10 and 11
      --- to report them. The cursor has no color, so OSC 12 reports `fg`.
      local function expect(fg, bg, row, col)
        screen:expect({
          condition = function()
            eq({ fg, bg }, { drawn(screen, row, col) })
          end,
        })
        eq(colors(fg, bg, fg), replies(query))
      end
      expect('101010', '202020', 1, 10)
      command('highlight WinNormal guifg=#b1b1b1 guibg=#b2b2b2')
      command('setlocal winhighlight=Normal:WinNormal')
      expect('b1b1b1', 'b2b2b2', 1, 10)
      command('highlight Half guibg=#f2f2f2')
      command('setlocal winhighlight=Normal:Half')
      expect('101010', 'f2f2f2', 1, 10)
      command('highlight Rev gui=reverse guifg=#e5e5e5 guibg=#e6e6e6')
      command('setlocal winhighlight=Normal:Rev')
      expect('e6e6e6', 'e5e5e5', 1, 10)
      command('setlocal winhighlight=')
      local ns = api.nvim_create_namespace('win')
      api.nvim_set_hl(ns, 'Normal', { fg = '#a1a1a1', bg = '#a2a2a2' })
      api.nvim_win_set_hl_ns(0, ns)
      expect('a1a1a1', 'a2a2a2', 1, 10)
      api.nvim_win_set_hl_ns(0, 0)
      expect('101010', '202020', 1, 10)

      local split = api.nvim_get_current_win()
      local term = api.nvim_get_current_buf()
      local float = api.nvim_open_win(term, true, {
        relative = 'editor',
        row = 3,
        col = 10,
        width = 30,
        height = 4,
      })
      expect('c1c1c1', 'c2c2c2', 4, 20)
      command('highlight NormalFloat guifg=#d1d1d1 guibg=#d2d2d2')
      expect('d1d1d1', 'd2d2d2', 4, 20)
      eq(
        '\027]21;foreground=rgb:d1/d1/d1;background=rgb:d2/d2/d2\007',
        replies('\027]21;foreground=?;background=?\007')
      )
      -- The program's colors still take precedence.
      eq('', replies('\027]11;#010203\007'))
      eq(colors('d1d1d1', '010203', 'd1d1d1'), replies(query))
      eq('', replies('\027]111\007'))
      eq(colors('d1d1d1', 'd2d2d2', 'd1d1d1'), replies(query))
      -- Without 'termguicolors', 'background' decides them, as before.
      command('set notermguicolors')
      eq(colors('000000', 'ffffff', '000000'), replies(query))
      command('set termguicolors')
      eq(colors('d1d1d1', 'd2d2d2', 'd1d1d1'), replies(query))

      -- Each terminal has its own: a new one in the float, while the first is in the split. It
      -- has the colors of its window at once, before the screen is drawn again.
      api.nvim_set_option_value('winhighlight', 'Normal:WinNormal', { win = split })
      local chan2 = exec_lua(function(q)
        local buf = vim.api.nvim_create_buf(true, false)
        vim.api.nvim_win_set_buf(0, buf)
        local id = vim.api.nvim_open_term(buf, {
          on_input = function(_, _, _, data)
            _G.input_data = _G.input_data .. data
          end,
        })
        vim.api.nvim_chan_send(id, q .. '\027[5n')
        return id
      end, query)
      eq(colors('d1d1d1', 'd2d2d2', 'd1d1d1'), received())
      screen:expect({
        condition = function()
          eq({ 'd1d1d1', 'd2d2d2' }, { drawn(screen, 4, 20) })
          eq({ 'b1b1b1', 'b2b2b2' }, { drawn(screen, 1, 5) })
        end,
      })
      eq(colors('d1d1d1', 'd2d2d2', 'd1d1d1'), replies(query, chan2))
      eq(colors('b1b1b1', 'b2b2b2', 'b1b1b1'), replies(query))

      -- A terminal in no window, or only in a hidden float, reports the global Normal's.
      api.nvim_set_current_win(split)
      api.nvim_win_set_buf(float, term)
      api.nvim_win_set_config(float, { hide = true })
      command('enew')
      screen:expect({
        condition = function()
          eq({ 'b1b1b1', 'b2b2b2' }, { drawn(screen, 0, 10) })
        end,
      })
      eq(colors('101010', '202020', '101010'), replies(query))
      -- Nor does the window that the editor borrows to run code in the buffer count, even shown.
      api.nvim_win_close(float, true)
      exec_lua(function(term_chan, q)
        local buf = vim.api.nvim_get_chan_info(term_chan).buffer
        vim.api.nvim_buf_call(buf, function()
          vim.api.nvim_win_set_config(0, { hide = false })
          vim.cmd('redraw')
          vim.api.nvim_chan_send(term_chan, q .. '\027[5n')
          vim.api.nvim_win_set_config(0, { hide = true })
        end)
      end, chan, query)
      eq(colors('101010', '202020', '101010'), received())
      -- Shown again, in a window that isn't the current one, it has that window's colors once the
      -- screen draws it.
      api.nvim_open_win(term, false, {
        relative = 'editor',
        row = 3,
        col = 10,
        width = 30,
        height = 4,
      })
      screen:expect({
        condition = function()
          eq({ 'd1d1d1', 'd2d2d2' }, { drawn(screen, 4, 20) })
        end,
      })
      eq(colors('d1d1d1', 'd2d2d2', 'd1d1d1'), replies(query))
    end)

    -- The window is the current window if it shows the terminal, else the window that the
    -- terminal was last used in if it still shows it, else the first window that shows it, the
    -- current tab page's first. NormalNC doesn't count (#806).
    it('report the colors of the window that the terminal was last used in #806', function()
      feed([[<C-\><C-N>]])
      local screen = Screen.new(50, 12)
      command('set termguicolors')
      command('highlight Normal guifg=#101010 guibg=#202020')
      command('highlight NormalFloat guifg=#c1c1c1 guibg=#c2c2c2')
      command('highlight WinA guifg=#a1a1a1 guibg=#a2a2a2')
      command('highlight WinNC guifg=#d1d1d1 guibg=#d2d2d2')
      command('highlight WinB guifg=#b1b1b1 guibg=#b2b2b2')
      command('highlight WinY guifg=#e1e1e1 guibg=#e2e2e2')
      -- The cursor has the same color in every window.
      command('highlight TermCursor gui=NONE guibg=#abcdef')
      local term = api.nvim_get_current_buf()
      local a = api.nvim_get_current_win()
      command('setlocal winhighlight=Normal:WinA,NormalNC:WinNC')
      eq(colors('a1a1a1', 'a2a2a2', 'abcdef'), replies(query))
      command('new')
      eq(colors('a1a1a1', 'a2a2a2', 'abcdef'), replies(query))
      local float = api.nvim_open_win(term, false, {
        relative = 'editor',
        row = 1,
        col = 5,
        width = 20,
        height = 3,
      })
      -- The float took the 'winhighlight' that the buffer last had, in `a`. Without it, entering
      -- the float doesn't redraw it.
      api.nvim_set_option_value('winhighlight', '', { win = float })
      eq(colors('a1a1a1', 'a2a2a2', 'abcdef'), replies(query))
      screen:expect({
        condition = function()
          eq({ 'c1c1c1', 'c2c2c2' }, { drawn(screen, 1, 10) })
        end,
      })
      api.nvim_set_current_win(float)
      eq(colors('c1c1c1', 'c2c2c2', 'abcdef'), replies(query))
      command('wincmd p')
      eq(colors('c1c1c1', 'c2c2c2', 'abcdef'), replies(query))
      -- The float no longer shows it.
      api.nvim_win_set_buf(float, api.nvim_create_buf(true, false))
      eq(colors('a1a1a1', 'a2a2a2', 'abcdef'), replies(query))
      local b = api.nvim_open_win(term, false, { split = 'below', win = a })
      api.nvim_set_option_value('winhighlight', 'Normal:WinB', { win = b })
      eq(colors('a1a1a1', 'a2a2a2', 'abcdef'), replies(query))
      command('tabnew')
      eq(colors('a1a1a1', 'a2a2a2', 'abcdef'), replies(query))
      local y = api.nvim_open_win(term, false, { split = 'right', win = 0 })
      api.nvim_set_option_value('winhighlight', 'Normal:WinY', { win = y })
      eq(colors('e1e1e1', 'e2e2e2', 'abcdef'), replies(query))
      command('tabprevious')
      eq(colors('a1a1a1', 'a2a2a2', 'abcdef'), replies(query))
      api.nvim_win_close(a, true)
      eq(colors('b1b1b1', 'b2b2b2', 'abcdef'), replies(query))
    end)

    -- `CSI ? 996 n` reports whether the background of the terminal's window is dark: by
    -- 'background' for the global Normal background, otherwise by its brightness. A program that
    -- sets mode 2031 is told when that changes. Neovim master reports 'background' (#806).
    it("report whether the background of the terminal's window is dark #806", function()
      feed([[<C-\><C-N>]])
      local screen = Screen.new(50, 10)
      command('set termguicolors background=dark')
      command('highlight Normal guifg=#e0e0e0 guibg=#202020')
      command('highlight NormalFloat guifg=#202020 guibg=#e0e0e0')
      eq('', replies('\027[?2031h'))
      eq('\027[?997;1n', replies('\027[?996n'))
      --- Waits until the terminal has sent `want`, and empties `_G.input_data`.
      local function expect_input(want)
        retry(nil, nil, function()
          eq(want, exec_lua('return _G.input_data'))
        end)
        exec_lua('_G.input_data = ""')
      end
      local split = api.nvim_get_current_win()
      local float = api.nvim_open_win(0, true, {
        relative = 'editor',
        row = 3,
        col = 10,
        width = 30,
        height = 4,
      })
      screen:expect({
        condition = function()
          eq({ '202020', 'e0e0e0' }, { drawn(screen, 4, 20) })
        end,
      })
      expect_input('\027[?997;2n')
      eq('\027[?997;2n', replies('\027[?996n'))
      -- 'background' doesn't change it for the window's own background.
      command('set background=light')
      eq('\027[?997;2n', replies('\027[?996n'))
      command('set background=dark')
      eq('\027[?997;2n', replies('\027[?996n'))
      -- Without 'termguicolors', 'background' decides it.
      command('set notermguicolors')
      expect_input('\027[?997;1n')
      eq('\027[?997;1n', replies('\027[?996n'))
      command('set termguicolors')
      expect_input('\027[?997;2n')
      api.nvim_set_current_win(split)
      expect_input('\027[?997;1n')
      eq('\027[?997;1n', replies('\027[?996n'))
      command('set background=light')
      expect_input('\027[?997;2n')
      -- Brightness counts green most and blue least: green is light, and magenta dark.
      api.nvim_set_current_win(float)
      command('highlight NormalFloat guifg=#000000 guibg=#00ff00')
      eq('\027[?997;2n', replies('\027[?996n'))
      command('highlight NormalFloat guifg=#000000 guibg=#ff00ff')
      expect_input('\027[?997;1n')
      eq('\027[?997;1n', replies('\027[?996n'))
    end)
  end)

  -- kitty's color protocol, OSC 21, as kitty's specification defines it (#808). Neovim master
  -- leaves out the fields of unknown keys and of colors that the terminal doesn't have, restores
  -- the default of a color given an empty value, and reports a palette key as a number (`01` as
  -- `1`).
  describe('OSC 21 #808', function()
    --- Sends `data` and DSR to the terminal, and returns the replies before DSR's.
    local function replies(data)
      api.nvim_chan_send(chan, data .. '\027[5n')
      local got
      retry(nil, nil, function()
        got = exec_lua('return _G.input_data')
        eq('\027[0n', got:sub(-4))
      end)
      exec_lua('_G.input_data = ""')
      return got:sub(1, -5)
    end

    local query = '\027]21;foreground=?;background=?;cursor=?;1=?\027\\'

    it('reports and sets the colors of OSC 4, 10, 11 and 12', function()
      -- The editor's colors, which OSC 10, 11 and 12 report too; a cursor without a color has
      -- no value.
      eq(
        '\027]21;foreground=rgb:00/00/00;background=rgb:ff/ff/ff;cursor=;1=rgb:cc/66/66\027\\',
        replies(query)
      )
      command('set termguicolors')
      command('highlight Normal guifg=#102030 guibg=#405060')
      command('highlight TermCursor gui=NONE guibg=#abcdef')
      eq(
        '\027]21;foreground=rgb:10/20/30;background=rgb:40/50/60;cursor=rgb:ab/cd/ef;1=rgb:cc/66/66\027\\',
        replies(query)
      )
      -- The colors that a program sets with OSC 21, OSC 4, 10, 11 or 12, which each reports.
      eq('', replies('\027]21;foreground=#112233;cursor=red;1=rgbi:0/0/1\007'))
      eq(
        '\027]10;rgb:1111/2222/3333\007\027]11;rgb:4040/5050/6060\007\027]12;rgb:ffff/0000/0000\007',
        replies('\027]10;?;?;?\007')
      )
      eq('\027]4;1;rgb:0000/0000/ffff\007', replies('\027]4;1;?\007'))
      eq('', replies('\027]11;#010203\007\027]4;2;#040506\007'))
      eq(
        '\027]21;background=rgb:01/02/03;2=rgb:04/05/06\007',
        replies('\027]21;background=?;2=?\007')
      )
      -- A key alone restores the default. An empty value leaves the cursor without a fixed
      -- color, so OSC 12 reports the foreground color, and changes no other color.
      eq('', replies('\027]21;foreground;background;1;2=;cursor=;2\007'))
      eq(
        '\027]21;foreground=rgb:10/20/30;background=rgb:40/50/60;cursor=;1=rgb:cc/66/66\027\\',
        replies(query)
      )
      eq('\027]12;rgb:1010/2020/3030\007', replies('\027]12;?\007'))
      eq('', replies('\027]21;foreground=;background=;3=\007'))
      eq(
        '\027]21;foreground=rgb:10/20/30;background=rgb:40/50/60;3=rgb:f0/c6/74\007',
        replies('\027]21;foreground=?;background=?;3=?\007')
      )
      eq('\027]21;cursor=rgb:ab/cd/ef\007', replies('\027]21;cursor\007\027]21;cursor=?\007'))
      -- An empty foreground or background value leaves the cursor's color as it is.
      eq('\027]21;cursor=rgb:ab/cd/ef\007', replies('\027]21;foreground=;background=;cursor=?\007'))
    end)

    it('reports colors that the terminal lacks without a value, and unknown keys', function()
      eq(
        '\027]21;selection_background=;foreground=rgb:00/00/00;unknown=bm9uc2Vuc2U;01=rgb:cc/66/66;'
          .. 'transparent_background_color7=\027\\',
        replies(
          '\027]21;selection_background=?;foreground=?;nonsense=?;01=?;transparent_background_color7=?\027\\'
        )
      )
      -- An unknown key is reported also without a query; its name is in Base64 without padding.
      eq(
        '\027]21;unknown=MjU2;unknown=IGZvcmVncm91bmQ\007',
        replies('\027]21;256=red; foreground=?;visual_bell=red\007')
      )
      eq('', replies('\027]21;selection_foreground;cursor_text=;foreground=bogus\007'))
    end)

    -- kitty's color encoding: `rgbi:` values with an exponent or out of range, which are
    -- clipped, an alpha value, which is ignored, and the name `debianred`. Neovim master ignores
    -- them, and reads `#3a7` as 33aa77.
    it("reads kitty's color encoding", function()
      eq(
        '\027]21;1=rgb:ff/80/00;2=rgb:ff/00/00;3=rgb:d7/07/51;4=rgb:30/a0/70\007',
        replies('\027]21;1=rgbi:1e0/5e-1/-1;2=red@0.5;3=DebianRed;4=#3a7;1=?;2=?;3=?;4=?\007')
      )
    end)
  end)

  -- XTGETTCAP: a program asks for terminfo capabilities by name (#771). Each name gets one reply,
  -- in order. Neovim master doesn't answer a name that it lacks, answers some that the terminal
  -- lacks (`kent`, `cols`), and gives the modified F3 keys values that the terminal doesn't send.
  describe('XTGETTCAP #771', function()
    local function hex(s)
      return (s:gsub('.', function(c)
        return ('%02X'):format(c:byte())
      end))
    end

    local function unhex(s)
      return (s:gsub('%x%x', function(h)
        return string.char(tonumber(h, 16))
      end))
    end

    --- Sends `data` and DSR, and returns the replies before DSR's.
    local function replies(data)
      api.nvim_chan_send(chan, data .. '\027[5n')
      local got
      retry(nil, nil, function()
        got = exec_lua('return _G.input_data')
        eq('\027[0n', got:sub(-4))
      end)
      exec_lua('_G.input_data = ""')
      return got:sub(1, -5)
    end

    --- The replies to a request for `elements` (hex-encoded names, or anything else), each
    --- `{ found, name, value }`.
    local function query(elements)
      local got = replies('\027P+q' .. table.concat(elements, ';') .. '\027\\')
      local answers = {}
      for status, body in got:gmatch('\027P([01])%+r([^\027]*)\027\\') do
        local name, value = body:match('^(%x*)=?(%x*)$')
        table.insert(answers, { status == '1', unhex(name), value ~= '' and unhex(value) or nil })
      end
      eq('', (got:gsub('\027P[01]%+r[^\027]*\027\\', '')))
      return answers
    end

    it('answers each name once, in order', function()
      local names = { 'Tc', 'RGB', 'setrgbf', 'setrgbb', 'Ms', 'TN', 'kent', 'cols', 'xyzzy' }
      local elements = {}
      for i, name in ipairs(names) do
        elements[i] = hex(name)
      end
      table.insert(elements, 'zz')
      table.insert(elements, '')
      eq({
        -- What Nvim asks for at startup: true color and the clipboard.
        { true, 'Tc', nil },
        { true, 'RGB', '8' },
        { true, 'setrgbf', '\\E[38:2:%p1%d:%p2%d:%p3%dm' },
        { true, 'setrgbb', '\\E[48:2:%p1%d:%p2%d:%p3%dm' },
        { true, 'Ms', '\\E]52;%p1%s;%p2%s\\007' },
        -- No terminfo entry describes the terminal, keypad Enter sends `\r` like Enter, and the
        -- size follows the window.
        { false, 'TN', nil },
        { false, 'kent', nil },
        { false, 'cols', nil },
        { false, 'xyzzy', nil },
        -- Elements that aren't hex-encoded names.
        { false, '', nil },
        { false, '', nil },
      }, query(elements))
    end)

    it('reports the bytes that each key sends', function()
      -- Each key capability and the key that sends it.
      local keys = {
        { 'kbs', '<BS>' },
        { 'kcbt', '<S-Tab>' },
        { 'kcub1', '<Left>' },
        { 'kcud1', '<Down>' },
        { 'kcuf1', '<Right>' },
        { 'kcuu1', '<Up>' },
        { 'kdch1', '<Del>' },
        { 'kend', '<End>' },
        { 'kent', '<kEnter>' },
        { 'khome', '<Home>' },
        { 'kich1', '<Insert>' },
        { 'kind', '<S-Down>' },
        { 'kri', '<S-Up>' },
        { 'knp', '<PageDown>' },
        { 'kpp', '<PageUp>' },
      }
      -- `kDC` is Shift+Delete, `kDC3` Alt+Delete, and so on, with xterm's modifier parameters.
      local mods =
        { [''] = 'S-', ['3'] = 'M-', ['4'] = 'M-S-', ['5'] = 'C-', ['6'] = 'C-S-', ['7'] = 'C-M-' }
      for _, base in ipairs({
        { 'kDC', 'Del' },
        { 'kDN', 'Down' },
        { 'kEND', 'End' },
        { 'kHOM', 'Home' },
        { 'kIC', 'Insert' },
        { 'kLFT', 'Left' },
        { 'kNXT', 'PageDown' },
        { 'kPRV', 'PageUp' },
        { 'kRIT', 'Right' },
        { 'kUP', 'Up' },
      }) do
        for _, suffix in ipairs({ '', '3', '4', '5', '6', '7' }) do
          table.insert(keys, { base[1] .. suffix, ('<%s%s>'):format(mods[suffix], base[2]) })
        end
      end
      -- `kf1` to `kf63` are F1 to F12, then with Shift, Control, Control+Shift, Alt and
      -- Alt+Shift, 12 at a time.
      local fmods = { '', 'S-', 'C-', 'C-S-', 'M-', 'M-S-' }
      for i = 1, 63 do
        local key = ('<%sF%d>'):format(fmods[math.floor((i - 1) / 12) + 1], (i - 1) % 12 + 1)
        table.insert(keys, { 'kf' .. i, key })
      end

      -- After `smkx`, as curses sends it.
      api.nvim_chan_send(chan, '\027[?1h\027=')
      local elements = {}
      for i, key in ipairs(keys) do
        elements[i] = hex(key[1])
      end
      local reported = {} ---@type [string, string, string][]
      for i, answer in ipairs(query(elements)) do
        eq(keys[i][1], answer[2])
        if answer[1] then
          table.insert(reported, { keys[i][1], keys[i][2], answer[3] })
        end
      end
      eq(true, #reported > 100, #reported)

      local typed = {}
      for i, key in ipairs(reported) do
        typed[i] = key[2] .. '|'
      end
      feed(table.concat(typed))
      local sent ---@type string[]
      retry(nil, nil, function()
        sent = vim.split(exec_lua('return _G.input_data'), '|', { plain = true })
        eq(#reported + 1, #sent)
      end)
      for i, key in ipairs(reported) do
        eq(key[3], sent[i], ('%s (%s)'):format(key[1], key[2]))
      end
    end)

    it('triggers TermRequest after it sends its reply', function()
      exec_lua(function()
        _G.requests = {}
        vim.api.nvim_create_autocmd('TermRequest', {
          callback = function(ev)
            table.insert(_G.requests, { ev.data.sequence, _G.input_data })
          end,
        })
      end)
      eq('\027P1+r5463\027\\', replies('\027P+q5463\027\\'))
      eq({ { '\027P+q5463', '\027P1+r5463\027\\' } }, exec_lua('return _G.requests'))
    end)
  end)

  it('unknown special keys are not sent', function()
    feed('aaa<Help>bbb')
    eq('aaabbb', exec_lua([[return _G.input_data]]))
  end)

  it('<Ignore> is no-op', function()
    feed('aaa<Ignore>bbb')
    eq('aaabbb', exec_lua([[return _G.input_data]]))
    eq({ mode = 't', blocking = false }, api.nvim_get_mode())
    feed([[<C-\><Ignore><C-N>]])
    eq({ mode = 'nt', blocking = false }, api.nvim_get_mode())
    feed('v')
    eq({ mode = 'v', blocking = false }, api.nvim_get_mode())
    feed('<Esc>')
    eq({ mode = 'nt', blocking = false }, api.nvim_get_mode())
    feed('i')
    eq({ mode = 't', blocking = false }, api.nvim_get_mode())
    feed([[<C-\><Ignore><C-O>]])
    eq({ mode = 'ntT', blocking = false }, api.nvim_get_mode())
    feed('v')
    eq({ mode = 'v', blocking = false }, api.nvim_get_mode())
    feed('<Esc>')
    eq({ mode = 't', blocking = false }, api.nvim_get_mode())
    fn.chanclose(chan)
    feed('<MouseMove>')
    eq({ mode = 't', blocking = false }, api.nvim_get_mode())
    feed('<Ignore>')
    eq({ mode = 't', blocking = false }, api.nvim_get_mode())
    eq('terminal', api.nvim_get_option_value('buftype', { buf = 0 }))
    feed('<Space>')
    eq({ mode = 'n', blocking = false }, api.nvim_get_mode())
    eq('', api.nvim_get_option_value('buftype', { buf = 0 }))
  end)
end)

describe('terminal saved cursor', function()
  local chan --- @type integer

  local function open_term()
    clear()
    chan = exec_lua(function()
      _G.input_data = ''
      return vim.api.nvim_open_term(0, {
        on_input = function(_, _, _, data)
          _G.input_data = _G.input_data .. data
        end,
      })
    end)
  end

  local function take_input()
    return exec_lua(function()
      local data = _G.input_data
      _G.input_data = ''
      return data
    end)
  end

  local function send(data)
    api.nvim_chan_send(chan, data)
    poke_eventloop()
  end

  --- Sends each sequence to a new terminal and waits until its first lines are as expected.
  local function expect_lines(cases)
    for _, case in ipairs(cases) do
      open_term()
      send(case[1])
      retry(nil, nil, function()
        eq(case[2], api.nvim_buf_get_lines(0, 0, #case[2], false), vim.inspect(case[1]))
      end)
    end
  end

  -- As in xterm and libghostty-vt, DECSC and DECRC use the active screen's saved cursor, and 1049
  -- saves on the screen that is active before it switches.
  it('keeps a saved cursor for each screen #557', function()
    expect_lines({
      { '\027[3;3H\027[?1049h\027[5;5H\0277\027[?1049lX', { '', '', '  X' } },
      { '\027[3;3H\027[?1049h\027[5;5H\0277\027[?1049l\0278X', { '', '', '  X' } },
      { '\027[3;3H\0277\027[?1047h\027[5;5H\0277\027[?1047l\0278X', { '', '', '  X' } },
      { '\027[3;3H\0277\027[?1047h\027[4;4H\027[?1049h\027[?1049lX', { '', '', '  X' } },
    })
  end)

  -- As in xterm and libghostty-vt, 1047 clears the alternate screen when it leaves it, not when it
  -- enters it; 1049 clears it when it enters it.
  it('clears the alternate screen when 1047 is reset #652', function()
    expect_lines({
      -- Setting 1047 again keeps what the program drew.
      { 'P\027[?1047hX\027[?1047h', { ' X' } },
      { 'P\027[?1047hX\027[?1047hY', { ' XY' } },
      -- The alternate screen shows nothing of the primary screen when entered.
      { 'P\027[?1047h', { '' } },
      { 'P\027[?1047hX\027[?1047l\027[?1047h', { '' } },
      { 'P\027[?1047hX\027[?1047lQ', { 'P Q' } },
      { 'P\027[?1047lQ', { 'PQ' } },
      { 'P\027[?1049hX\027[?1049h', { '' } },
      -- 1049 doesn't clear the alternate screen when it leaves it.
      { 'P\027[?1049hX\027[?1049l\027[?1047h', { ' X' } },
      -- RIS empties the alternate screen and makes its lines single width, as libghostty-vt
      -- removes that screen.
      { 'P\027[?1047hX\027c\027[?1047hY', { 'Y' } },
      { '\027[?1047h\027#6X\027c\027[?1047h' .. ('a'):rep(50), { ('a'):rep(50) } },
    })
  end)

  -- Mode 47 switches screens as in xterm and libghostty-vt: it neither saves nor restores the
  -- cursor, and clears neither screen. DECRQM reports 47, like 1047 and 1049, from whether the
  -- alternate screen is active, as xterm does; Neovim reports each mode from when it is set
  -- until it is reset (#553).
  it('switches screens with mode 47 #641', function()
    expect_lines({
      { 'P\027[?47hA\027[?47lQ', { 'P Q' } },
      { 'P\027[?47hA', { ' A' } },
      { 'P\027[?47hA\027[?47l\027[?47h', { ' A' } },
      { 'P\027[?47hA\027[?47l\027[?47hB', { ' AB' } },
      { 'P\027[?1047hX\027[?1047l\027[?47h', { '' } },
      { 'P\027[?47hX\027[?47l\027[?1047h', { ' X' } },
      { 'P\027[?1049hX\027[?1049l\027[?47h', { ' X' } },
      { 'P\027[?1047hX\027[?47l\027[?1047h', { ' X' } },
      { 'P\027[?47hX\027[?1047lQ', { 'P Q' } },
    })
    for _, case in ipairs({
      { '', '\027[?47$p', '\027[?47;2$y' },
      {
        '\027[?47h',
        '\027[?47$p\027[?1047$p\027[?1049$p',
        '\027[?47;1$y\027[?1047;1$y\027[?1049;1$y',
      },
      { '\027[?47h\027[?47l', '\027[?47$p', '\027[?47;2$y' },
      { '\027[?1049h', '\027[?47$p', '\027[?47;1$y' },
      { '\027[?47h\027[?1047l', '\027[?47$p', '\027[?47;2$y' },
    }) do
      open_term()
      send(case[1])
      take_input()
      send(case[2])
      eq(case[3], take_input(), vim.inspect(case[1]))
    end
  end)

  -- A resize moves each saved cursor with its text and keeps the row it is on, as libghostty-vt
  -- does. A saved cursor whose row goes into history moves to the top-left. One in the blanks
  -- after a line's text stays as far after the text, where libghostty-vt moves it back onto the
  -- text when the rewrapped line ends at the right edge. The buffer keeps each line whole, so the
  -- text that the cursor writes is in the line that it moved with (#971).
  it('moves with its text when the terminal is resized #653', function()
    local lines =
      'tty ready\r\nline1\r\nline2\r\nline3\r\nline4\r\nline5\r\nline6\r\nline7\r\nline8\r\n'
    local text = ('abcdefghij'):rep(8)
    for _, case in ipairs({
      -- Saved on the blank row below line8, then up to line7: the blank row stays.
      { lines .. '\0277\027[4;2H', { 'resize 4' }, '\0278X', 'X', 10 },
      -- Saved on line4, which goes into history.
      { lines .. '\027[1;4H\0277\027[6;1H', { 'resize 4' }, '\0278X', 'Xine6', 7 },
      -- Saved on line8 while lines go into history and come back.
      { lines .. '\027[5;3H\0277\027[6;1H', { 'resize 3', 'resize 6' }, '\0278X', 'liXe8', 9 },
      -- Saved on column 66 of a line that rewraps.
      {
        text:sub(1, 70) .. '\r\n\027[1;66H\0277\027[3;1H',
        { 'set columns=40' },
        '\0278X',
        text:sub(1, 65) .. 'X' .. text:sub(67, 70),
        1,
      },
      -- Saved while waiting to wrap: still waiting at the right edge, and one column right of the
      -- text after a second resize, so the text that it writes continues the line.
      { text .. '\0277\r\n', { 'set columns=40' }, '\0278XY', text .. 'XY', 1 },
      { text .. '\0277\r\n', { 'set columns=39', 'set columns=40' }, '\0278XY', text .. 'XY', 1 },
      -- Saved two columns after a 78-character line that ends at the right edge when rewrapped.
      {
        text:sub(1, 78) .. '\027[C\0277\r\n',
        { 'set columns=39' },
        '\0278X',
        text:sub(1, 78) .. ' X',
        1,
      },
    }) do
      open_term()
      command('resize 6')
      wait_term_size(chan, 6, api.nvim_win_get_width(0))
      send(case[1])
      for _, cmd in ipairs(case[2]) do
        command(cmd)
        wait_term_size(chan, api.nvim_win_get_height(0), api.nvim_win_get_width(0))
      end
      send(case[3])
      retry(nil, nil, function()
        local line = api.nvim_buf_get_lines(0, case[5] - 1, case[5], false)[1] or ''
        eq(case[4], (line:gsub('%s+$', '')), vim.inspect(case))
      end)
    end
  end)

  -- DECSC saves what VT510 lists: the position, SGR, the character sets and single shift, the
  -- wrap flag, origin mode and DECSCA. It doesn't save the cursor's visibility, blink or shape.
  it('saves what VT510 lists #558', function()
    expect_lines({
      { '\027[5;10r\027[?6h\0277\027[?6l\0278\027[HX', { '', '', '', '', 'X' } },
      { '\027(0\0277\027(B\0278q', { '─' } },
      { '\027*0\027N\0277q\0278q', { '─' } },
      { '\027[1;80HA\0277\027[1;1H\0278B', { (' '):rep(79) .. 'AB', '' } },
      { '\027[1"q\0277\027[0"q\0278Z\027[?2K', { 'Z' } },
    })
    for _, case in ipairs({
      { '\027[?6h\0277\027[?6l\0278', '\027[?6$p', '\027[?6;1$y' },
      { '\027[?25l\0277\027[?25h\0278', '\027[?25$p', '\027[?25;1$y' },
      -- Nothing saved.
      { '\0278', '\027[?25$p', '\027[?25;1$y' },
      { '\027[?12h\0277\027[?12l\0278', '\027[?12$p', '\027[?12;2$y' },
      { '\027[4 q\0277\027[2 q\0278', '\027P$q q\027\\', '\027P1$r2 q\027\\' },
    }) do
      open_term()
      send(case[1])
      take_input()
      send(case[2])
      eq(case[3], take_input(), vim.inspect(case[1]))
    end
  end)

  -- While DECLRMM (69) is reset, CSI s is SCOSC and CSI u is SCORC, sharing DECSC's saved cursor.
  -- As in xterm and libghostty-vt, CSI s with parameters does nothing then, and DECSLRM only sets
  -- margins while DECLRMM is set. As in xterm, CSI u with a parameter, `0` included, does nothing.
  -- Neovim restores the cursor whatever the parameters; the maintainer kept Nero's behavior.
  it('saves the cursor with CSI s and restores it with CSI u #559', function()
    expect_lines({
      { '\027[3;5H\027[sX', { '', '', '    X' } },
      { '\027[3;5H\027[s\027[HX\027[uY', { 'X', '', '    Y' } },
      { '\027[3;5H\027[uY', { 'Y', '', '' } },
      { '\027[3;5H\027[s\027[HX\0278Y', { 'X', '', '    Y' } },
      { '\027[3;5H\0277\027[HX\027[uY', { 'X', '', '    Y' } },
      { '\027(0\027[s\027(B\027[uq', { '─' } },
      { '\027[3;5H\027[s\027[?1049h\027[2;2H\027[s\027[?1049l\027[uY', { '', '', '    Y' } },
      { '\027[3;5H\027[2;10sX', { '', '', '    X' } },
      { '\027[3;5H\027[s\027[?69h\027[HX\027[uY', { 'X', '', '    Y' } },
      { '\027[?69h\027[3;5H\027[sX', { 'X', '', '' } },
      { '\027[3;5H\027[s\027[HX\027[1uY', { 'XY', '', '' } },
      { '\027[3;5H\027[s\027[HX\027[0uY', { 'XY', '', '' } },
    })
  end)

  it('ignores invalid DECSLRM and resets the margins with DECLRMM #559', function()
    expect_lines({
      { '\027[?69h\027[3;5H\027[10;2sX', { '', '', '    X' } },
      -- Margins at columns 5-10 move only those columns of row 1 when SU scrolls.
      {
        '0123456789ABCDEF\027[?69h\027[5;10s\027[S',
        { '0123      ABCDEF' },
      },
      {
        '0123456789ABCDEF\027[?69h\027[5;10s\027[?69l\027[?69h\027[S',
        { '0123456789ABCDEF' },
      },
    })
    open_term()
    send('\027[?69h\027[5;10s\027[?69l\027[?69h')
    take_input()
    send('\027P$qs\027\\')
    eq('\027P1$r1;80s\027\\', take_input())
  end)

  -- As in xterm and libghostty-vt, text, IRM, CR and horizontal cursor movement stay within the
  -- left and right margins. Margins are at columns 5-10, and rows 1-3 are filled first where the
  -- expected row shows it. Right of the right margin, CR goes to column 1, as in xterm, and HT and
  -- CHT go to the next tab stop. Neovim moves CR to the left margin and leaves HT and CHT in
  -- place there, and xterm moves HT and CHT back to the right margin; the maintainer kept Nero's
  -- behavior.
  local fill = '\027[1;1H0123456789ABCDEF\r\n0123456789ABCDEF\r\n0123456789ABCDEF'
  local margins = '\027[?69h\027[5;10s'
  local row = '0123456789ABCDEF'

  it('wraps and inserts text within the left and right margins #564', function()
    expect_lines({
      { margins .. '\027[2;5Habcdefghij', { '', '    abcdef', '    ghij' } },
      { margins .. '\027[2;5Habcdefghijklmnop', { '', '    abcdef', '    ghijkl', '    mnop' } },
      { margins .. '\027[2;1H0123456789xy', { '', '0123456789', '    xy' } },
      { margins .. '\027[2;12Habcdefghij', { '', '           abcdefghij' } },
      { margins .. '\027[2;9H漢字', { '', '        漢', '    字' } },
      { margins .. '\027[2;10H漢', { '', '', '    漢' } },
      { margins .. '\027[?7l\027[2;5Habcdefghij', { '', '    abcdej' } },
      { fill .. margins .. '\027[4h\027[2;6HXY', { row, '01234XY567ABCDEF', row } },
      { fill .. margins .. '\027[4h\027[2;10HX', { row, '012345678XABCDEF', row } },
      { fill .. margins .. '\027[4h\027[2;2HXY', { row, '0XY3456789ABCDEF', row } },
      { fill .. margins .. '\027[4h\027[2;13HXY', { row, '0123456789ABXYEF', row } },
    })
  end)

  it('keeps CR and horizontal cursor movement within the left and right margins #564', function()
    expect_lines({
      { fill .. margins .. '\027[2;8H\rZ', { row, '0123Z56789ABCDEF', row } },
      { fill .. margins .. '\027[2;2H\rZ', { row, 'Z123456789ABCDEF', row } },
      { fill .. margins .. '\027[?6h\027[2;3H\rZ', { row, '0123Z56789ABCDEF', row } },
      { fill .. margins .. '\027[20h\027[2;8H\nZ', { row, row, '0123Z56789ABCDEF' } },
      { fill .. margins .. '\027[2;8H\027EZ', { row, row, '0123Z56789ABCDEF' } },
      { fill .. margins .. '\027[1;8H\027[EZ', { row, '0123Z56789ABCDEF', row } },
      { fill .. margins .. '\027[3;8H\027[FZ', { row, '0123Z56789ABCDEF', row } },
      { fill .. margins .. '\027[2;5H\bZ', { row, '0123Z56789ABCDEF', row } },
      { fill .. margins .. '\027[2;3H\bZ', { row, '0Z23456789ABCDEF', row } },
      { fill .. margins .. '\027[2;6H\027[5DZ', { row, '0123Z56789ABCDEF', row } },
      { fill .. margins .. '\027[2;3H\027[5DZ', { row, 'Z123456789ABCDEF', row } },
      { fill .. margins .. '\027[2;6H\027[10CZ', { row, '012345678ZABCDEF', row } },
      { fill .. margins .. '\027[2;12H\027[10CZ', { row, '0123456789ABCDEF     Z', row } },
      { margins .. '\027[2;6H\t\tZ', { '', '         Z' } },
      { margins .. '\027[2;6H\027[2IZ', { '', '         Z' } },
      { fill .. margins .. '\027[2;12H\rZ', { row, 'Z123456789ABCDEF', row } },
      { margins .. '\027[2;12H\tZ', { '', (' '):rep(16) .. 'Z' } },
      { margins .. '\027[2;12H\027[IZ', { '', (' '):rep(16) .. 'Z' } },
    })
  end)

  -- In origin mode, CHA and HPA count the column from the left margin, as CUP does, and stop at the
  -- right margin, as in xterm and libghostty-vt.
  it('counts CHA and HPA columns from the left margin in origin mode #800', function()
    local origin = fill .. margins .. '\027[?6h\027[2;3H'
    expect_lines({
      { origin .. '\027[3GZ', { row, '012345Z789ABCDEF', row } },
      { origin .. '\027[3`Z', { row, '012345Z789ABCDEF', row } },
      { origin .. '\027[GZ', { row, '0123Z56789ABCDEF', row } },
      { origin .. '\027[9GZ', { row, '012345678ZABCDEF', row } },
      { origin .. '\027[9`Z', { row, '012345678ZABCDEF', row } },
      { fill .. margins .. '\027[2;8H\027[3GZ', { row, '01Z3456789ABCDEF', row } },
      { fill .. margins .. '\027[2;8H\027[3`Z', { row, '01Z3456789ABCDEF', row } },
    })
  end)

  -- In origin mode, CPR and DECXCPR report the position relative to the top and left margins, as
  -- CUP takes it, as in xterm and libghostty-vt.
  it('reports the position within the margins in origin mode #801', function()
    open_term()
    send(margins .. '\027[2;5r\027[?6h\027[2;3H\027[6n\027[?6n')
    eq('\027[2;3R\027[?2;3;1R', take_input())
    send('\027[?6l\027[2;3H\027[6n\027[?6n')
    eq('\027[2;3R\027[?2;3;1R', take_input())
    send('\027[?6h\027[9;99H\027[6n')
    eq('\027[4;6R', take_input())
  end)

  -- In origin mode, DECRC and SCORC move a position outside the margins to the nearest one inside
  -- them, as DEC STD 070 specifies, so the program's next character stays within the margins and
  -- CPR reports where the cursor is. A position inside them stays, whatever the margins were when
  -- it was saved, and a cursor saved outside origin mode is restored as saved. A pending wrap ends
  -- if the column changes. Neovim restores the position outside the margins, and xterm does above
  -- or left of them. In origin mode, CBT stops at the left margin, as in Neovim (#748).
  it('restores the cursor within the margins in origin mode #802', function()
    local rows = 'r1\r\nr2\r\nr3\r\nr4\r\nr5\r\nr6'
    -- The cursor is saved above, below, left or right of where the margins are when it's restored.
    local above = rows .. '\027[2;3r\027[?6h\0277\027[5;6r\0278'
    local below = rows .. '\027[4;5r\027[?6h\027[2;1H\0277\027[1;2r\0278'
    local left = rows .. '\027[?69h\027[1;9s\027[?6h\027[3;2H\0277\027[4;8s\0278'
    local right = rows .. '\027[?69h\027[1;9s\027[?6h\027[3;8H\0277\027[2;4s\0278'
    local lr = rows .. '\027[?69h\027[1;9s\027[?6h'
    expect_lines({
      { above .. 'Z', { 'r1', 'r2', 'r3', 'r4', 'Z5', 'r6' } },
      { below .. 'Z', { 'r1', 'Z2', 'r3', 'r4', 'r5', 'r6' } },
      { left .. 'Z', { 'r1', 'r2', 'r3 Z', 'r4', 'r5', 'r6' } },
      { right .. 'Z', { 'r1', 'r2', 'r3 Z', 'r4', 'r5', 'r6' } },
      { rows .. '\027[2;3r\027[?6h\027[s\027[5;6r\027[uZ', { 'r1', 'r2', 'r3', 'r4', 'Z5', 'r6' } },
      -- Row 3, the second of rows 2-5, stays row 3 when the region becomes the whole screen.
      {
        rows .. '\027[2;5r\027[?6h\027[2;1H\0277\027[r\0278Z',
        { 'r1', 'r2', 'Z3', 'r4', 'r5', 'r6' },
      },
      { rows .. '\027[2;1H\0277\027[5;6r\027[?6h\0278Z', { 'r1', 'Z2', 'r3', 'r4', 'r5', 'r6' } },
      -- `x` in column 9 waits to wrap. It stops waiting when the column becomes 4, and not when
      -- only the row changes.
      {
        lr .. '\027[3;9Hx\0277\027[2;4s\0278Z',
        { 'r1', 'r2', 'r3 Z    x', 'r4', 'r5', 'r6' },
      },
      {
        lr .. '\027[2;9Hx\0277\027[4;5r\0278Z',
        { 'r1', 'r2      x', 'r3', 'r4', 'Z5', 'r6' },
      },
      { rows .. '\027[?69h\027[4;8s\027[?6h\027[3;3H\027[ZZ', { 'r1', 'r2', 'r3 Z', 'r4' } },
      { rows .. '\027[?69h\027[4;8s\027[3;6H\027[ZZ', { 'r1', 'r2', 'Z3', 'r4' } },
    })
    open_term()
    send(below .. '\027[6n')
    eq('\027[2;1R', take_input())
  end)

  -- VPB and HPB are the inverses of VPR and HPR, as ECMA-48 pairs them: outside origin mode they
  -- move past the top and left margins, and HPB doesn't wrap back to the row above with reverse
  -- wraparound. Neovim treats them as CUU and CUB, which stop at the margins and wrap back; the
  -- maintainer kept Nero's behavior.
  it('moves VPB and HPB past the margins, as VPR and HPR #572', function()
    local lines = 'aaaa\r\nbbbb\r\ncccc\r\ndddd'
    local a85 = ('a'):rep(85)
    expect_lines({
      { lines .. '\027[2;3r\027[3;1H\027[5kZ', { 'Zaaa', 'bbbb', 'cccc', 'dddd' } },
      { lines .. '\027[2;3r\027[4;1H\027[5kZ', { 'Zaaa', 'bbbb', 'cccc', 'dddd' } },
      { lines .. '\027[2;3r\027[?6h\027[2;1H\027[5kZ', { 'aaaa', 'Zbbb', 'cccc', 'dddd' } },
      { fill .. margins .. '\027[2;8H\027[5jZ', { row, '01Z3456789ABCDEF', row } },
      { '\027[?45h' .. a85 .. '\027[2;1H\027[jX', { ('a'):rep(80) .. 'Xaaaa', '' } },
      { '\027[?1045h' .. a85 .. '\027[2;1H\027[jX', { ('a'):rep(80) .. 'Xaaaa', '' } },
    })
  end)

  -- With autowrap set, BS and CUB at the left margin continue at the right margin of the row above,
  -- as in xterm and libghostty-vt: with reverse wraparound (45) if that row wrapped into this one,
  -- stopping at the top margin, and with extended reverse wraparound (1045) whether or not it did,
  -- going from the top margin to the bottom margin. A pending wrap takes one of the moves.
  it('moves BS and CUB back across lines with reverse wraparound #642', function()
    local a85 = ('a'):rep(85)
    local sp = (' '):rep(79)
    expect_lines({
      -- X in the last column ends the row's wrap into the next row (#972).
      { '\027[?45h' .. a85 .. '\027[2;1H\bX', { ('a'):rep(79) .. 'X', 'aaaaa', '' } },
      { '\027[?45h' .. a85 .. '\027[2;1H\027[3DX', { ('a'):rep(77) .. 'X' .. ('a'):rep(7), '' } },
      { '\027[?45h' .. a85 .. '\027[2;1H\027[99DX', { 'X' .. ('a'):rep(84), '' } },
      {
        '\027[?45h' .. ('a'):rep(165) .. '\027[3;1H\027[82DX',
        { ('a'):rep(78) .. 'X' .. ('a'):rep(86), '', '' },
      },
      { '\027[?45hab\r\ncd\027[2;1H\bX', { 'ab', 'Xd' } },
      { '\027[?45h' .. ('a'):rep(80) .. '\bX', { ('a'):rep(79) .. 'X' } },
      { '\027[?45hab\027[1;1H\bX', { 'Xb' } },
      { '\027[?45h\027[3;5r\027[2;1H\bX', { '', '', 'X' } },
      { '\027[?1045hab\r\ncd\027[2;1H\bX', { 'ab' .. sp:sub(3) .. 'X', 'cd' } },
      { '\027[?1045hab\027[1;3r\bX', { 'ab', '', sp .. 'X' } },
      { '\027[?1045h\027[1;3r\027[2;5H\027[1000DX', { sp:sub(36) .. 'X' } },
      { '\027[?1045h\027[1;3r\027[2;5H\027[65535DX', { sp:sub(11) .. 'X' } },
      { '\027[?1045h\027[3;5r\027[1;1H\027[3DX', { 'X' } },
      {
        '\027[?45h' .. margins .. '\027[2;5Habcdefghij\027[3;5H\bX',
        { '', '    abcdef', '    Xhij' },
      },
      {
        '\027[?1045h' .. margins .. '\027[2;5Habcdefghij\027[3;5H\bX',
        { '', '    abcdeX', '    ghij' },
      },
      {
        '\027[?1045h' .. margins .. '\027[2;5Habcdefghij\027[3;2H\027[3DX',
        { '', '    abcdXf', '    ghij' },
      },
      -- Without autowrap, or after DECSTR, BS stops at the left margin.
      { '\027[?45h\027[?7l' .. a85 .. '\027[2;1H\bX', { ('a'):rep(80), 'X' } },
      { '\027[?45h\027[!p' .. a85 .. '\027[2;1H\bX', { ('a'):rep(80) .. 'Xaaaa', '' } },
    })
    open_term()
    send('\027[?45$p\027[?1045$p\027[?45h\027[?1045h\027[?45$p\027[?1045$p')
    send('\027[?45l\027[?45$p\027[!p\027[?1045$p')
    eq(
      '\027[?45;2$y\027[?1045;2$y\027[?45;1$y\027[?1045;1$y\027[?45;2$y\027[?1045;2$y',
      take_input()
    )
  end)

  -- As in xterm and libghostty-vt, CUU, CUD, CNL and CPL stop at the top and bottom margins unless
  -- the cursor starts outside them.
  it('keeps vertical cursor movement within the top and bottom margins #565', function()
    local lines = 'aaaa\r\nbbbb\r\ncccc\r\ndddd'
    expect_lines({
      { lines .. '\027[2;3r\027[3;1H\027[5AZ', { 'aaaa', 'Zbbb', 'cccc', 'dddd', '', '' } },
      { lines .. '\027[2;3r\027[4;1H\027[5AZ', { 'aaaa', 'Zbbb', 'cccc', 'dddd', '', '' } },
      { lines .. '\027[3;4r\027[2;1H\027[5AZ', { 'Zaaa', 'bbbb', 'cccc', 'dddd', '', '' } },
      { lines .. '\027[1;2r\027[1;1H\027[5BZ', { 'aaaa', 'Zbbb', 'cccc', 'dddd', '', '' } },
      { lines .. '\027[3;4r\027[1;1H\027[9BZ', { 'aaaa', 'bbbb', 'cccc', 'Zddd', '', '' } },
      { lines .. '\027[1;2r\027[3;1H\027[2BZ', { 'aaaa', 'bbbb', 'cccc', 'dddd', 'Z', '' } },
      { lines .. '\027[2;3r\027[2;3H\027[5EZ', { 'aaaa', 'bbbb', 'Zccc', 'dddd', '', '' } },
      { lines .. '\027[2;3r\027[3;3H\027[5FZ', { 'aaaa', 'Zbbb', 'cccc', 'dddd', '', '' } },
    })
  end)

  -- As in libghostty-vt and xterm, DECSTBM ignores margins that don't leave at least two rows, after
  -- it takes a bottom margin of 0 or below the screen as the last row. The region, the cursor and
  -- a pending wrap stay as they were.
  it('ignores top and bottom margins that leave fewer than two rows #746', function()
    local fill = 'r1\r\nr2\r\nr3\r\nr4\r\nr5'
    for _, case in ipairs({
      { 5, fill .. '\027[3;5H\027[4;2rZ', { 'r1', 'r2', 'r3  Z', 'r4', 'r5' } },
      { 5, fill .. '\027[3;5H\027[30;40rZ', { 'r1', 'r2', 'r3  Z', 'r4', 'r5' } },
      { 5, fill .. '\027[3;5H\027[5;5rZ', { 'r1', 'r2', 'r3  Z', 'r4', 'r5' } },
      { 5, fill .. '\027[3;3rZ', { 'r1', 'r2', 'r3', 'r4', 'r5Z' } },
      { 5, fill .. '\027[3;3r\027[3;1H\nZ', { 'r1', 'r2', 'r3', 'Z4', 'r5' } },
      { 5, fill .. '\027[2;4r\027[4;2r\027[4;1H\nZ', { 'r1', 'r3', 'r4', 'Z', 'r5' } },
      { 5, fill .. '\027[?6h\027[2;4r\027[2;3H\027[4;2rZ', { 'r1', 'r2', 'r3Z', 'r4', 'r5' } },
      { 5, ('x'):rep(80) .. '\027[3;3rZ', { ('x'):rep(80) .. 'Z', '', '', '' } },
      { 5, fill .. '\027[2;0r\027[5;1H\nZ', { 'r1', 'r3', 'r4', 'r5', 'Z' } },
      { 1, 'abc\027[rZ', { 'abcZ' } },
      { 1, 'abc\027[1;1rZ', { 'abcZ' } },
      -- Margins that leave at least two rows are set and move the cursor home.
      { 5, fill .. '\027[2;4rZ', { 'Z1', 'r2', 'r3', 'r4', 'r5' } },
      { 5, fill .. '\027[2;0rZ', { 'Z1', 'r2', 'r3', 'r4', 'r5' } },
      { 2, 'ab\r\ncd\027[rZ', { 'Zb', 'cd' } },
    }) do
      clear()
      command('resize ' .. case[1])
      local term = api.nvim_open_term(0, {})
      api.nvim_chan_send(term, case[2])
      retry(nil, nil, function()
        eq(case[3], api.nvim_buf_get_lines(0, 0, -1, false), vim.inspect(case[2]))
      end)
    end
  end)

  -- As libghostty-vt's `resize` does, a resize that changes the number of rows or columns resets
  -- the scroll region and the left and right margins to the whole screen. Origin mode and DECLRMM
  -- stay set.
  it('resets the scroll region and margins on a resize #751', function()
    local fill = 'r1\r\nr2\r\nr3\r\nr4\r\nr5'
    for _, case in ipairs({
      { '\027[2;4r', 'resize 6', '\027[6;1H\nZ', { 'r1', 'r2', 'r3', 'r4', 'r5', '', 'Z' } },
      { '\027[2;4r', 'resize 4', '\027[4;1H\nZ', { 'r1', 'r2', 'r3', 'r4', 'r5', 'Z' } },
      { '\027[2;4r', 'set columns=100', '\027[5;1H\nZ', { 'r1', 'r2', 'r3', 'r4', 'r5', 'Z' } },
      { '\027[?6h\027[2;4r', 'resize 6', '\027[1;1HZ', { 'Z1', 'r2', 'r3', 'r4', 'r5', '' } },
      {
        '\027[?69h\027[1;5s',
        'set columns=100',
        '\027[1;1Habcdefgh',
        { 'abcdefgh', 'r2', 'r3', 'r4', 'r5' },
      },
      {
        '\027[?69h\027[1;5s',
        'resize 6',
        '\027[1;1Habcdefgh',
        { 'abcdefgh', 'r2', 'r3', 'r4', 'r5', '' },
      },
    }) do
      clear()
      command('resize 5')
      local term = exec_lua(function()
        _G.input_data = ''
        return vim.api.nvim_open_term(0, {
          on_input = function(_, _, _, data)
            _G.input_data = _G.input_data .. data
          end,
        })
      end)
      -- Mode 2048 reports each new size once the terminal has it.
      api.nvim_chan_send(term, fill .. case[1] .. '\027[?2048h')
      retry(nil, nil, function()
        neq('', exec_lua('return _G.input_data'))
      end)
      exec_lua('_G.input_data = ""')
      command(case[2])
      retry(nil, nil, function()
        neq('', exec_lua('return _G.input_data'))
      end)
      api.nvim_chan_send(term, case[3])
      retry(nil, nil, function()
        eq(case[4], api.nvim_buf_get_lines(0, 0, -1, false), vim.inspect(case))
      end)
    end
  end)

  -- As libghostty-vt's `decaln` does, DECALN resets the scroll region, the left and right margins
  -- and origin mode, moves the cursor home, which ends a pending wrap, and ends each row's soft
  -- wrap. It writes the `E`s unprotected, without a hyperlink, and with only the colors of the
  -- pen, whose other attributes it turns off. As DEC STD 070 specifies, every row becomes single
  -- width; libghostty-vt has no double-width rows.
  it('resets the cursor, margins, origin mode and soft wraps for DECALN #755', function()
    local E = ('E'):rep(80)
    --- A row of `E`s with `text` from column `col`.
    local function E_with(col, text)
      return E:sub(1, col - 1) .. text .. E:sub(col + #text)
    end
    expect_lines({
      { 'abc\027[3;5H\027#8Z', { E_with(1, 'Z'), E, E } },
      { ('x'):rep(80) .. '\027#8Z', { E_with(1, 'Z'), E } },
      { '\027[2;4r\027#8\027[4;1H\nZ', { E, E, E, E, E_with(1, 'Z') } },
      { '\027[2;4r\027#8\027[2;1H\027MZ', { E_with(1, 'Z'), E } },
      { '\027[2;4r\027[?6h\027#8\027[1;1HZ', { E_with(1, 'Z'), E } },
      { '\027[?6h\027#8\027[2;4r\027[1;1HZ', { E_with(1, 'Z'), E } },
      { '\027[?69h\027[5;10s\027#8\027[1;9Habcd', { E_with(9, 'abcd') } },
      { '\027[?69h\027[5;10s\027#8\027[1;9H\rZ', { E_with(1, 'Z') } },
      -- DECLRMM stays set: CSI 3;6 s sets the left and right margins.
      { '\027[?69h\027#8\027[3;6s\027[2;5H123', { E, E_with(5, '12'), E_with(3, '3') } },
      { '\027[1"q\027#8\027[0"q\027[?2J\027[HZ', { 'Z', '', '' } },
      -- DECSCA stays for the text after the `E`s.
      { '\027[1"q\027#8\027[HZ\027[?2J', { 'Z', '', '' } },
      { '\027#6\027#8\027[1;15HZ', { E_with(15, 'Z') } },
      { '\027[2;1H\027#3\027[3;1H\027#4\027#8\027[3;15HZ', { E, E, E_with(15, 'Z') } },
    })

    -- Rows that a line wrapped onto before DECALN don't join when the screen gets wider.
    open_term()
    send(('x'):rep(100) .. '\027#8')
    command('set columns=120')
    retry(nil, nil, function()
      eq({ E, E, E }, api.nvim_buf_get_lines(0, 0, 3, false))
    end)
  end)

  it('keeps only the colors and no hyperlink for the E of DECALN #755', function()
    clear()
    local screen = Screen.new(20, 4)
    screen:add_extra_attr_ids({
      [100] = { foreground = tonumber('0x010203') },
      [101] = { url = 'http://a.test' },
    })
    local term = api.nvim_open_term(0, {})
    -- Bold, faint, italic, underline, blink, reverse, conceal, strikethrough, overline and an
    -- underline color; the color stays for the `E`s and the `Z` after them.
    api.nvim_chan_send(term, '\027[1;2;3;4;5;7;8;9;53;58:5:2;38;2;1;2;3m\027#8\027[2;1HZ')
    screen:expect([[
      {100:^EEEEEEEEEEEEEEEEEEEE}|
      {100:ZEEEEEEEEEEEEEEEEEEE}|
      {100:EEEEEEEEEEEEEEEEEEEE}|
                          |
    ]])
    api.nvim_chan_send(term, '\027[m\027]8;;http://a.test\027\\\027#8\027[2;1HZ')
    screen:expect([[
      ^EEEEEEEEEEEEEEEEEEEE|
      {101:Z}EEEEEEEEEEEEEEEEEEE|
      EEEEEEEEEEEEEEEEEEEE|
                          |
    ]])
  end)

  --- An OSC 133 sequence with `text` after `133;`, terminated by ST or by `term`.
  local function osc133(text, term)
    return '\027]133;' .. text .. (term or '\027\\')
  end

  -- As libghostty-vt does, OSC 133;A and N, alone or followed by `;` and options, and L alone start
  -- a fresh line: unless the cursor is in the initial column, the left margin or the first column
  -- left of it, a carriage return and a line feed, which scrolls as LF does. Other commands don't,
  -- and neither do strings that libghostty-vt rejects, such as one over 2048 bytes after `133;`.
  it('starts a fresh line for OSC 133;A, N and L #689', function()
    local x79, margins = ('x'):rep(79), '\027[?69h\027[5;20s'
    local cases = {}
    for _, text in ipairs({ 'A', 'N', 'L', 'A;', 'A;aid=1', 'N;aid=1', 'A;' .. ('x'):rep(2046) }) do
      table.insert(cases, { 'abc' .. osc133(text) .. 'X', { 'abc', 'X' } })
    end
    for _, text in ipairs({
      'P',
      'B',
      'I',
      'C',
      'D;0',
      'P;k=s',
      'Z',
      '',
      'Ax',
      'a',
      'L;',
      'L;x',
      'A;' .. ('x'):rep(2047),
      'N;' .. ('x'):rep(2047),
    }) do
      table.insert(cases, { 'abc' .. osc133(text) .. 'X', { 'abcX' } })
    end
    vim.list_extend(cases, {
      { 'abc' .. osc133('A', '\007') .. 'X', { 'abc', 'X' } },
      { 'abc\027]133\027\\X', { 'abcX' } },
      { 'abc\027]0133;A\027\\X', { 'abcX' } },
      -- In the initial column nothing happens.
      { 'abc\r' .. osc133('A') .. 'X', { 'Xbc', '' } },
      { x79 .. osc133('A') .. 'X', { x79, 'X' } },
      { margins .. '\027[1;10Habc' .. osc133('A') .. 'X', { '         abc', '    X' } },
      { margins .. '\027[1;3Habc' .. osc133('A') .. 'X', { '  abc', '    X' } },
      { margins .. '\027[1;2Ha' .. osc133('A') .. 'X', { ' a', 'X' } },
      { margins .. '\027[1;5H' .. osc133('A') .. 'X', { '    X', '' } },
      { margins .. '\027[1;1H' .. osc133('A') .. 'X', { 'X', '' } },
    })
    expect_lines(cases)
    -- A string can arrive in parts, even the command's digits.
    for _, case in ipairs({
      { 'abc\027]133;', 'A\027\\X', { 'abc', 'X' } },
      { 'abc\027]13', '3;A\027\\X', { 'abc', 'X' } },
      { 'abc\027]133;A', ';aid=1\027\\X', { 'abc', 'X' } },
      { 'abc\027]133;L', 'x\027\\X', { 'abcX' } },
    }) do
      open_term()
      send(case[1])
      send(case[2])
      retry(nil, nil, function()
        eq(case[3], api.nvim_buf_get_lines(0, 0, #case[3], false), vim.inspect(case))
      end)
    end
    -- At the bottom of the screen or of a region the line feed scrolls. Below the region on the
    -- last row it can't move the cursor. In origin mode the cursor goes to the next row.
    local fill = 'r1\r\nr2\r\nr3\r\nr4\r\nr5'
    for _, case in ipairs({
      { 3, 'r1\r\nr2\r\nr3' .. osc133('A') .. 'X', { 'r1', 'r2', 'r3', 'X' } },
      {
        6,
        fill .. '\027[2;4r\027[4;3H' .. osc133('A') .. 'X',
        { 'r1', 'r3', 'r4', 'X', 'r5', '' },
      },
      {
        6,
        fill .. '\r\nr6\027[2;4r\027[6;3H' .. osc133('A') .. 'X',
        { 'r1', 'r2', 'r3', 'r4', 'r5', 'X6' },
      },
      { 6, '\027[?6h\027[2;4r\027[1;3H' .. osc133('A') .. 'X', { '', '', 'X', '', '', '' } },
    }) do
      clear()
      command('resize ' .. case[1])
      local term = api.nvim_open_term(0, {})
      api.nvim_chan_send(term, case[2])
      retry(nil, nil, function()
        eq(case[3], api.nvim_buf_get_lines(0, 0, -1, false), vim.inspect(case[2]))
      end)
    end
  end)

  -- As libghostty-vt does, after the fresh line, OSC 133;A and N with the cursor in the first
  -- column end the wrap into the cursor's row, since a new prompt starts its own line. L, P and B
  -- keep it, and so does A in another column. The lines show which rows still continue a line, and
  -- still do after the terminal widens.
  it('ends the wrap into the row of a new prompt #689', function()
    local a, b = ('a'):rep(80), ('b'):rep(20)
    local b80c20 = ('b'):rep(80) .. ('c'):rep(20)
    local margins = '\027[?69h\027[5;20s'
    for _, case in ipairs({
      { a .. b .. '\027[2;1H' .. osc133('A'), { a, b } },
      { a .. b .. '\027[2;1H' .. osc133('N'), { a, b } },
      { a .. b .. '\027[2;1H' .. osc133('A;aid=1'), { a, b } },
      { a .. b .. '\027[2;1H' .. osc133('A') .. 'X', { a, 'X' .. b:sub(2) } },
      { a .. b .. '\027[2;1H' .. osc133('L'), { a .. b } },
      { a .. b .. '\027[2;1H' .. osc133('P'), { a .. b } },
      { a .. b .. '\027[2;1H' .. osc133('B'), { a .. b } },
      -- From another column the fresh line goes to the first column of the next row.
      { a .. b .. '\027[2;5H' .. osc133('A'), { a .. b } },
      { a .. b80c20 .. '\027[1;5H' .. osc133('A'), { a, b80c20 } },
      -- At the left margin nothing happens; left of it the first column is the initial column.
      { a .. b .. margins .. '\027[2;5H' .. osc133('A') .. '\027[?69l', { a .. b } },
      { a .. b .. margins .. '\027[2;1H' .. osc133('A') .. '\027[?69l', { a, b } },
      -- The fresh line replaces a pending wrap, so the next row doesn't continue the line.
      { a .. osc133('A') .. 'X', { a, 'X' } },
      { a .. osc133('P') .. 'X', { a .. 'X' } },
    }) do
      expect_widened(case[1], case[2])
    end
  end)

  -- The fresh line comes before TermRequest, which reports the cursor after it, so the mark of the
  -- prompt that OSC 133;A starts is on the prompt's row.
  it('reports the cursor after the fresh line of OSC 133 #689', function()
    local x80 = ('x'):rep(80)
    for _, case in ipairs({
      { 6, 'out\r\nabc' .. osc133('A') .. '$', { 'out', 'abc', '$' }, { 3, 0 }, { 3 } },
      { 6, 'out\r\n' .. osc133('A') .. '$', { 'out', '$' }, { 2, 0 }, { 2 } },
      { 6, x80 .. osc133('A') .. '$', { x80, '$' }, { 2, 0 }, { 2 } },
      { 6, 'out\r\nabc' .. osc133('N') .. '$', { 'out', 'abc', '$' }, { 3, 0 }, {} },
      { 6, 'out\r\nabc' .. osc133('L') .. '$', { 'out', 'abc', '$' }, { 3, 0 }, {} },
      { 3, 'r1\r\nr2\r\nr3' .. osc133('A') .. '$', { 'r1', 'r2', 'r3', '$' }, { 4, 0 }, { 4 } },
    }) do
      clear()
      command('resize ' .. case[1])
      exec_lua(function()
        _G.cursor = nil
        vim.api.nvim_create_autocmd('TermRequest', {
          callback = function(ev)
            _G.cursor = ev.data.cursor
          end,
        })
      end)
      local term = api.nvim_open_term(0, {})
      api.nvim_chan_send(term, case[2])
      retry(nil, nil, function()
        eq(case[3], api.nvim_buf_get_lines(0, 0, #case[3], false), vim.inspect(case[2]))
        eq(case[4], exec_lua('return _G.cursor'), vim.inspect(case[2]))
        local ns = api.nvim_get_namespaces()['nvim.terminal.prompt']
        local rows = vim.tbl_map(function(mark)
          return mark[2] + 1
        end, api.nvim_buf_get_extmarks(0, ns, 0, -1, {}))
        eq(case[5], rows, vim.inspect(case[2]))
      end)
    end
  end)

  -- The default handler marks a prompt at the request's column, a byte of its line (#916). After the
  -- fresh line, that is the first column: 0, or the left margin. A prompt whose text comes in a
  -- later write than OSC 133;A is marked at the end of the line as the handler sees it, as an
  -- extmark can't be past it, and refreshes don't move the mark. Neovim marks column 0 (#966).
  it('marks a prompt at its column #966', function()
    local A = osc133('A')
    local margin = '\027[?69h\027[11;80s'
    local pad = (' '):rep(10)
    local wide = ('字'):rep(5)
    for _, case in ipairs({
      -- In the first column.
      { { 'out' .. A .. '$ ' }, { 'out', '$ ' }, { 1, 0 } },
      -- At a left margin, in the same write as its text.
      { { margin .. '\027[1;11Hout' .. A .. '$ ' }, { pad .. 'out', pad .. '$ ' }, { 1, 10 } },
      -- After five characters of two cells and three bytes left of the margin.
      {
        { margin .. '\027[2;1H' .. wide .. '\027[1;11Hout' .. A .. '$ ' },
        { pad .. 'out', wide .. '$ ' },
        { 1, 15 },
      },
      -- At a left margin, with its text in a later write.
      { { margin .. '\027[1;11Hout' .. A, '$ ' }, { pad .. 'out', pad .. '$ ' }, { 1, 0 } },
    }) do
      clear()
      local term = api.nvim_open_term(0, {})
      local ns = api.nvim_get_namespaces()['nvim.terminal.prompt']
      local function marks()
        return vim.tbl_map(function(mark)
          return { mark[2], mark[3] }
        end, api.nvim_buf_get_extmarks(0, ns, 0, -1, {}))
      end
      for _, output in ipairs(case[1]) do
        api.nvim_chan_send(term, output)
        -- The handler has run before the next write.
        retry(nil, nil, function()
          eq(1, #marks(), vim.inspect(case[1]))
        end)
      end
      retry(nil, nil, function()
        eq(case[2], api.nvim_buf_get_lines(0, 0, 2, true), vim.inspect(case[1]))
      end)
      eq({ case[3] }, marks(), vim.inspect(case[1]))
      -- `]]` goes to the mark.
      api.nvim_win_set_cursor(0, { 1, 0 })
      feed(']]')
      eq({ case[3][1] + 1, case[3][2] }, api.nvim_win_get_cursor(0), vim.inspect(case[1]))
    end
  end)

  -- `]]` and `[[` go to the nearest prompt on a line after or before the cursor's, wherever the
  -- cursor and the mark are in their lines. Neovim searches from the cursor's column of the next
  -- or previous line, so `]]` skips a prompt left of that column and `[[` one right of it (#963).
  it('jumps to the prompt on the next or previous line #963', function()
    clear()
    local term = api.nvim_open_term(0, {})
    local A = osc133('A')
    api.nvim_chan_send(
      term,
      A .. '$ one\r\nout\r\n' .. A .. '$ three\r\nout\r\n  $ five\r\nout\r\nend'
    )
    local lines = { '$ one', 'out', '$ three', 'out', '  $ five', 'out', 'end' }
    retry(nil, nil, function()
      eq(lines, api.nvim_buf_get_lines(0, 0, 7, false))
    end)
    -- A prompt in column 2, as a handler can mark one.
    local ns = api.nvim_get_namespaces()['nvim.terminal.prompt']
    api.nvim_buf_set_extmark(0, ns, 4, 2, { right_gravity = false })
    for _, case in ipairs({
      { { 2, 0 }, ']]', { 3, 0 } },
      { { 2, 2 }, ']]', { 3, 0 } },
      { { 4, 0 }, ']]', { 5, 2 } },
      { { 4, 2 }, ']]', { 5, 2 } },
      { { 3, 4 }, ']]', { 5, 2 } },
      { { 1, 0 }, '2]]', { 5, 2 } },
      { { 6, 0 }, ']]', { 6, 0 } },
      { { 6, 2 }, '[[', { 5, 2 } },
      { { 6, 0 }, '[[', { 5, 2 } },
      { { 4, 2 }, '[[', { 3, 0 } },
      { { 5, 1 }, '[[', { 3, 0 } },
      { { 3, 4 }, '[[', { 1, 0 } },
      { { 7, 2 }, '2[[', { 3, 0 } },
      { { 1, 3 }, '[[', { 1, 3 } },
    }) do
      api.nvim_win_set_cursor(0, case[1])
      feed(case[2])
      eq(case[3], api.nvim_win_get_cursor(0), vim.inspect(case))
    end
  end)

  --- Sends each case's output to a new terminal `rows` rows high (6 by default), runs the case's
  --- `cmd` if it has one and waits until the terminal has the window's size, then sends the case's
  --- ending, by default `CSI H CSI 2 J Z` (what a shell sends for Ctrl-L, then a character), and
  --- waits until the buffer's lines, without trailing blanks, are as expected.
  local function expect_clear(cases)
    for _, case in ipairs(cases) do
      clear()
      command('resize ' .. (case.rows or 6))
      local term = open_term_with_input()
      local fin = case.fin or '\027[H\027[2JZ'
      if case.cmd then
        api.nvim_chan_send(term, case[1])
        poke_eventloop()
        command(case.cmd)
        wait_term_size(term, api.nvim_win_get_height(0), api.nvim_win_get_width(0))
        api.nvim_chan_send(term, fin)
      else
        api.nvim_chan_send(term, case[1] .. fin)
      end
      retry(nil, nil, function()
        local lines = api.nvim_buf_get_lines(0, 0, -1, false)
        for i, line in ipairs(lines) do
          lines[i] = line:gsub('%s+$', '')
        end
        while lines[#lines] == '' do
          table.remove(lines)
        end
        eq(case[2], lines, vim.inspect(case[1]))
      end)
    end
  end

  local pre = 'out1\r\nout2\r\n'
  local A, B, C, D = osc133('A'), osc133('B'), osc133('C'), osc133('D;0')
  local x77, x23, x100 = ('x'):rep(77), ('x'):rep(23), ('x'):rep(100)

  -- As in libghostty-vt, ED 2 on the primary screen first moves the screen into history when the
  -- cursor writes a prompt or input (after OSC 133;A, N, P, B or I, until C or D) and the last row
  -- with text, or a row below it, is marked as a prompt: OSC 133;A, N and P mark the cursor's row,
  -- a line feed while the cursor writes a prompt or input other than OSC 133;I's marks the row it
  -- reaches, and C in the first column removes the row's mark. So Ctrl-L at a prompt keeps the
  -- output above it. Otherwise ED 2 only erases.
  it('moves the screen into history for ED 2 at a shell prompt #690', function()
    local all = { 'out1', 'out2', 'p$', 'Z' }
    expect_clear({
      { pre .. A .. 'p$ ' .. B, all },
      { pre .. A .. 'p$ ' .. B, all, fin = '\027[2JZ' },
      { pre .. A .. 'p$ ' .. B .. 'cmd', { 'out1', 'out2', 'p$ cmd', 'Z' } },
      { pre .. A .. 'p$ ' .. B .. '\r\nnoise', { 'out1', 'out2', 'p$', 'noise', 'Z' } },
      { pre .. A .. 'p$ ', all },
      { pre .. osc133('N') .. 'p$ ' .. B, all },
      { pre .. osc133('P') .. 'p$ ', all },
      { pre .. 'out3' .. osc133('P') .. 'p$' .. B, { 'out1', 'out2', 'out3p$', 'Z' } },
      { pre .. osc133('A;k=c') .. 'p$ ' .. B, all },
      {
        pre .. 'out3' .. C .. '\r\n' .. osc133('P;k=c') .. '> ' .. B,
        { 'out1', 'out2', 'out3', '>', 'Z' },
      },
      {
        pre .. A .. 'p$ ' .. B .. 'cmd' .. C .. '\r\nres\r\n' .. D .. A .. 'q$ ' .. B,
        { 'out1', 'out2', 'p$ cmd', 'res', 'q$', 'Z' },
      },
      { pre .. A .. 'p$ ' .. osc133('I') .. 'cmd', { 'out1', 'out2', 'p$ cmd', 'Z' } },
      {
        pre .. A .. 'p$ ' .. B .. 'cmd\r\nab' .. C .. 'res' .. B,
        { 'out1', 'out2', 'p$ cmd', 'abres', 'Z' },
      },
      { pre .. 'p$ ' .. B .. 'cmd\r\nmore', { 'out1', 'out2', 'p$ cmd', 'more', 'Z' } },
      { pre .. A .. 'p$ ' .. B .. ('x'):rep(100), { 'out1', 'out2', 'p$ ' .. x100, 'Z' } },
      { pre .. A .. ('x'):rep(100), { 'out1', 'out2', x100, 'Z' } },
      { pre .. A .. 'p$ ' .. C .. '\0277' .. B .. '\0278', all },
      { pre .. A .. 'p$ ' .. B .. '\027[!p', all },
      { pre .. A .. 'p$ ' .. B, all, fin = '\027[3J\027[H\027[2JZ' },
      {
        pre .. A .. 'p$ ' .. B,
        { 'out1', 'out2', 'p$', 'Y' },
        fin = '\027[H\027[2JZ\027[H\027[2JY',
      },
      { pre .. A .. 'p$ ' .. B, all, fin = '\027[H\027[?2JZ' },
      -- The cursor stays where the scroll moved it, and in origin mode then goes to the nearest
      -- position within the margins (#802).
      {
        '\027[3;5r\027[?6ha' .. A .. 'p$' .. B,
        { '', '', 'a', 'p$', '', '', 'Z' },
        fin = '\027[2JZ',
      },
      -- Only blank rows below the prompt, even with a background color.
      {
        pre .. A .. 'p$ ' .. B .. '\027[5;1H\027[41m\027[K\027[m',
        { 'out1', 'out2', 'p$', '', '', 'Z' },
      },
      -- Not at a prompt: only erases.
      { pre .. A .. 'p$ ' .. B .. 'cmd' .. C .. '\r\nres\r\n' .. D, { 'Z' } },
      { pre .. A .. 'p$ ' .. osc133('I') .. 'cmd\r\nnoise', { 'Z' } },
      { pre .. A .. 'p$ ' .. B .. 'cmd\r\n' .. C .. 'res' .. B, { 'Z' } },
      { pre .. A .. 'p$ ' .. osc133('I') .. ('x'):rep(100), { 'Z' } },
      { pre .. A .. 'p$ ' .. B .. '\027[5;1Hjunk', { 'Z' } },
      { pre .. A .. 'p$ ' .. B .. '\027[5;1H\027[41m \027[0m', { 'Z' } },
      { pre .. 'p$ ' .. B .. 'cmd', { 'Z' } },
      { pre .. 'x' .. osc133('L') .. B .. 'cmd', { 'Z' } },
      { pre .. A .. 'p$ ' .. B .. '\027cx', { 'Z' } },
      { pre .. A .. 'p$ ' .. B .. '\027cx' .. B, { 'Z' } },
      { pre .. A .. 'p$ ' .. B .. '\0277' .. C .. '\0278', { 'Z' } },
    })
  end)

  -- As in libghostty-vt, edits move a prompt mark with its row's cells. ED 0, ED 1, DL, DECALN
  -- and RIS remove the marks of the rows they erase, except the cursor's row for ED 0 and ED 1;
  -- DECSED, EL and ECH keep them. Between left and right margins, a row that receives another's
  -- cells keeps either one's mark, and a row that loses them keeps its own.
  it('moves and removes prompt marks with edits #690', function()
    local margins = '\027[?69h\027[1;10s'
    expect_clear({
      { pre .. A .. 'p$ ' .. B .. '\027[H\027[JX', { 'Z' } },
      { pre .. A .. 'p$ ' .. B .. '\027[4;1H\027[1JX', { 'Z' } },
      { pre .. A .. 'p$ ' .. B .. '\027[4;1H\027[1J\027[HX', { 'Z' } },
      { pre .. A .. 'p$ ' .. B .. '\027[H\027[?JX', { 'X', 'Z' } },
      { pre .. A .. 'p$ ' .. B .. '\027[4;1H\027[?1J\027[HX', { 'X', 'Z' } },
      { pre .. A .. 'p$ ' .. B .. '\027[2K', { 'out1', 'out2', 'Z' } },
      { pre .. A .. 'p$ ' .. B .. '\027[1G\027[5X', { 'out1', 'out2', 'Z' } },
      { pre .. A .. 'p$ ' .. B .. '\027#8\027[4;1H\027[J', { 'Z' } },
      { 'o1\r\no2\r\n' .. A .. 'p$' .. C .. '\r\nr1' .. B, { 'o1', 'Z' }, rows = 3 },
      {
        pre .. A .. 'p$' .. C .. '\027[3;1H\027[L\027[3;1Hnew' .. B,
        { 'out1', 'out2', 'new', 'p$', 'Z' },
      },
      { pre .. 'r3\r\n' .. A .. 'p$' .. C .. '\027[3;1H\027[M\027[4;1Hnew' .. B, { 'Z' } },
      { pre .. A .. 'p$' .. C .. '\027[3;1H\027[M' .. B, { 'Z' } },
      { pre .. A .. 'p$' .. C .. '\027[S\027[5;1Hnew' .. B, { 'out1', 'Z' } },
      {
        pre .. A .. 'p$' .. C .. '\027[2;4r\027[4;1H\n\027[r\027[3;1H' .. C .. B,
        { 'out1', 'p$', 'Z' },
      },
      -- Between left and right margins.
      {
        pre .. A .. 'p$' .. C .. margins .. '\027[3;1H\027[L\027[?69l\027[3;20Hnew' .. B,
        { 'out1', 'out2', (' '):rep(19) .. 'new', 'p$', 'Z' },
      },
      {
        pre
          .. A
          .. 'p$'
          .. C
          .. margins
          .. '\027[1;1H\027[L\027[?69l\027[4;1H'
          .. C
          .. '\027[2K'
          .. B,
        { '', 'out1', 'out2', 'Z' },
      },
      {
        pre .. A .. 'p$' .. C .. margins .. '\027[3;1H\027[M\027[?69l' .. B,
        { 'out1', 'out2', 'Z' },
      },
      {
        'o1\r\no2\r\n'
          .. A
          .. 'p$'
          .. C
          .. margins
          .. '\027[3;1H\n\027[?69l\027[3;1H'
          .. C
          .. '\027[2K'
          .. B,
        { 'o2', 'p$', 'Z' },
        rows = 3,
      },
      -- A line feed with input from OSC 133;B marks the row it reaches; one from OSC 133;I ends
      -- the input.
      {
        'o1\r\no2\r\n' .. A .. 'p$ ' .. B .. 'cmd\r\n\027[2;1H' .. C .. '\027[2K' .. B,
        { 'o1', 'o2', 'Z' },
        rows = 3,
      },
      { 'o1\r\no2\r\n' .. A .. 'p$ ' .. osc133('I') .. 'cmd\r\n\027[2K', { 'o1', 'Z' }, rows = 3 },
    })
  end)

  -- As in libghostty-vt, each screen's cursor has its own OSC 133 state, and modes 47 and 1047,
  -- and 1049 when it enters the alternate screen, copy it to the screen they switch to. ED 2 on
  -- the alternate screen only erases. DECCOLM, which erases the screen, also moves it into history
  -- at a prompt. It erases before it resizes (#644), so wrapped rows keep the width they were
  -- written at; libghostty-vt resizes first and moves the rows reflowed.
  it("keeps each screen's OSC 133 state #690", function()
    local all = { 'out1', 'out2', 'p$', 'Z' }
    expect_clear({
      { '\027[?1049h' .. A .. 'p$ ' .. B, { 'W' }, fin = '\027[H\027[2JZ\027[?1049lW' },
      { pre .. A .. 'p$ ' .. B .. '\027[?1049halt\027[?1049l', all },
      { pre .. A .. 'p$ ' .. B .. '\027[?1049h' .. C .. 'alt\027[?1049l', all },
      { pre .. A .. 'p$ ' .. C .. '\027[?1049h' .. B .. '\027[?1049l', { 'Z' } },
      { pre .. A .. 'p$ ' .. B .. '\027[?47h' .. C .. 'alt\027[?47l', { 'Z' } },
      { pre .. A .. 'p$ ' .. B .. '\027[?1047h' .. C .. 'alt\027[?1047l', { 'Z' } },
      { pre .. A .. 'p$ ' .. C .. '\027[?47h' .. B .. '\027[?47l', all },
      {
        pre .. '\027[?47h' .. A .. 'p$ ' .. B .. '\027[?47l\r\nmore',
        { 'out1', 'out2', '', 'more', 'Z' },
      },
      { pre .. A .. 'p$ ' .. B .. '\027[?40h\027[?3h', all, fin = 'Z' },
      {
        pre .. A .. 'p$ ' .. B .. x77 .. x23 .. '\027[?40h\027[?3h',
        { 'out1', 'out2', 'p$ ' .. x100, 'Z' },
        fin = 'Z',
      },
      { '\027[?40h\027[?3h' .. pre .. A .. 'p$ ' .. B .. '\027[?3l', all, fin = 'Z' },
      { pre .. A .. 'p$ ' .. C .. '\027[?40h\027[?3h', { 'Z' }, fin = 'Z' },
    })
  end)

  -- As in libghostty-vt, a resize keeps the rows' prompt marks, also through history, so Ctrl-L at
  -- a prompt keeps the output above it after a resize. A row takes the mark of the row whose cells
  -- start it, a row that a line wraps onto continues a prompt, and a blank row with a mark stays
  -- when the terminal gets narrower; a smaller height removes blank rows from the bottom, marked or
  -- not. With the cursor above the bottom row, a taller terminal adds blank rows in libghostty-vt
  -- instead of taking rows back from history (#760), so the cases that take rows back keep the
  -- cursor on the bottom row.
  it('keeps prompt marks through a resize and history #756', function()
    local function xs(count)
      return ('x'):rep(count)
    end
    local all = { 'out1', 'out2', 'p$', 'Z' }
    local o12 = 'o1\r\no2\r\n'
    local P = osc133('P')
    local blank_prompt = xs(100) .. '\027[6;1H' .. P .. '\027[3;1H'
    expect_clear({
      { pre .. A .. 'p$ ' .. B, all, cmd = 'set columns=40' },
      { pre .. A .. B, { 'out1', 'out2', 'Z' }, cmd = 'set columns=40' },
      { pre .. A .. 'p$ ' .. B .. '\r\n', all, cmd = 'set columns=40' },
      { pre .. A .. 'p$ ' .. B, all, cmd = 'resize 3' },
      { pre .. A .. 'p$ ' .. B, all, cmd = 'resize 9' },
      {
        pre .. A .. 'p$ ' .. C .. xs(60) .. B,
        { 'out1', 'out2', 'p$ ' .. xs(60), 'Z' },
        cmd = 'set columns=40',
      },
      {
        pre .. A .. 'p$ ' .. B .. xs(60),
        { 'out1', 'out2', 'p$ ' .. xs(60), 'Z' },
        cmd = 'set columns=40',
      },
      {
        pre .. A .. 'p$ ' .. C .. xs(100) .. B,
        { 'out1', 'out2', 'p$ ' .. xs(100), 'Z' },
        cmd = 'set columns=120',
      },
      -- A prompt that starts partway through a row.
      { xs(90) .. P .. 'p$ ' .. B, { xs(90) .. 'p$', 'Z' }, cmd = 'set columns=120' },
      { xs(90) .. P .. 'p$ ' .. B, { xs(90) .. 'p$', 'Z' }, cmd = 'set columns=50' },
      { xs(100) .. P .. 'p$ ' .. B, { xs(100) .. 'p$', 'Z' }, cmd = 'set columns=40' },
      -- A blank row with a mark below the cursor.
      { blank_prompt, { xs(100), 'Z' }, cmd = 'set columns=40' },
      { blank_prompt, { xs(100), 'Z' }, cmd = 'set columns=120' },
      { blank_prompt, { 'Z' }, cmd = 'resize 4' },
      { xs(81) .. '\r\027[K' .. P .. '\027[4;1H', { xs(80), 'Z' }, cmd = 'set columns=40' },
      -- The last row with text has no mark.
      { pre .. A .. 'p$ ' .. B .. '\027[5;1Hzzz', { 'Z' }, cmd = 'set columns=40' },
      -- Rows that line feeds or SU move into history, taken back by a taller terminal.
      {
        o12 .. A .. 'p$' .. C .. '\r\n\r\n\r\n' .. B,
        { 'o1', 'o2', 'p$', 'Z' },
        rows = 3,
        cmd = 'resize 6',
      },
      {
        'o1\r\n' .. A .. 'p$ ' .. B .. '\r\n\r\n\r\n',
        { 'o1', 'p$', 'Z' },
        rows = 3,
        cmd = 'resize 6',
      },
      {
        o12 .. A .. 'p$ ' .. B .. '\027[3S',
        { 'o1', 'o2', 'p$', 'Z' },
        rows = 3,
        cmd = 'resize 6',
      },
      {
        o12 .. A .. 'p$ ' .. B .. '\027[1S',
        { 'o1', 'o2', 'p$', 'Z' },
        rows = 3,
        cmd = 'resize 6',
      },
      {
        'o1\r\n' .. A .. 'p$ ' .. B .. xs(100) .. '\027[3S',
        { 'o1', 'p$ ' .. xs(100), 'Z' },
        rows = 3,
        cmd = 'resize 6',
      },
      {
        pre .. A .. 'p$ ' .. B .. '\r\nzzz\027[3S',
        { 'out1', 'out2', 'p$', 'zzz', 'Z' },
        rows = 3,
        cmd = 'resize 6',
      },
      -- The primary screen resized while the alternate screen shows.
      {
        pre .. A .. 'p$ ' .. B .. '\027[?1049h',
        all,
        cmd = 'set columns=40',
        fin = '\027[?1049l\027[H\027[2JZ',
      },
    })
  end)

  -- As in libghostty-vt, when one resize makes the terminal both shorter and narrower, blank rows
  -- at the bottom go first, marked as prompts or not, and the rest is re-wrapped, where a marked
  -- blank row counts as a column. A wider terminal removes them too. A floating window changes
  -- both sizes in one resize.
  it('removes blank prompt rows from the bottom in a resize of both sizes #756', function()
    local x12 = ('x'):rep(12)
    local continued = x12 .. '\r\027[K' .. osc133('P;k=c')
    for _, case in ipairs({
      { '\027[4;1H' .. continued .. '\027[4;1H', 3, 5, { '', '', 'T', 'Z' .. ('x'):rep(9) } },
      { 'o1\r\no2\r\n' .. continued .. '\027[1;1H', 4, 5, { 'o1', 'T2', ('x'):rep(10) } },
      -- The cleared row keeps continuing the row above it.
      { 'o1\r\no2\r\n' .. continued .. '\027[5;1Hz', 3, 5, { 'o1', 'o2', 'xxxxxTxxxx', 'zZ' } },
      { 'o1\027[5;1H' .. osc133('P') .. '\027[1;3H', 3, 20, { 'T1Z' } },
    }) do
      clear()
      local buf = api.nvim_create_buf(true, false)
      local config = { relative = 'editor', row = 0, col = 0, width = 10, height = 5 }
      local win = api.nvim_open_win(buf, true, config)
      local term = open_term_with_input()
      api.nvim_chan_send(term, case[1])
      poke_eventloop()
      api.nvim_win_set_config(
        win,
        vim.tbl_extend('force', config, {
          height = case[2],
          width = case[3],
        })
      )
      wait_term_size(term, case[2], case[3])
      api.nvim_chan_send(term, 'Z\027[1;1HT')
      retry(nil, nil, function()
        local lines = api.nvim_buf_get_lines(buf, 0, -1, false)
        for i, line in ipairs(lines) do
          lines[i] = line:gsub('%s+$', '')
        end
        while lines[#lines] == '' do
          table.remove(lines)
        end
        eq(case[4], lines, vim.inspect(case[1]))
      end)
    end
  end)

  --- The buffer's lines without trailing blanks or blank lines at the end.
  local function trimmed_lines()
    local lines = api.nvim_buf_get_lines(0, 0, -1, false)
    for i, line in ipairs(lines) do
      lines[i] = line:gsub('%s+$', '')
    end
    while lines[#lines] == '' do
      table.remove(lines)
    end
    return lines
  end

  --- `lines` without the last `Z` and the blanks before it, and without blank lines at the end.
  local function without_z(lines)
    lines = vim.deepcopy(lines)
    for i = #lines, 1, -1 do
      if lines[i]:find('Z$') then
        lines[i] = lines[i]:sub(1, -2):gsub('%s+$', '')
        break
      end
    end
    while lines[#lines] == '' do
      table.remove(lines)
    end
    return lines
  end

  --- Runs `cmd` to resize the terminal of `term`, opened by `open_term_with_input()`, and waits
  --- until the terminal has its window's size and its buffer's lines are `lines`. Neovim resizes a
  --- terminal only when it next refreshes it, so text sent right after `cmd` would come before the
  --- resize (#758).
  local function resize_to(term, cmd, lines)
    command(cmd)
    wait_term_size(term, api.nvim_win_get_height(0), api.nvim_win_get_width(0))
    retry(nil, nil, function()
      eq(lines, trimmed_lines(), cmd)
    end)
  end

  -- As in libghostty-vt, a resize clears the prompt of a shell that said with OSC 133;A's or N's
  -- `redraw` option that it redraws it: with `redraw=1` from the prompt's first row, which can be
  -- in history, to the bottom, and with `redraw=last` only the line the cursor is on. The option
  -- lasts until an A or N with a valid one, and the first `redraw` option decides. The cleared rows
  -- keep their places and the cursor and saved cursor their columns, so the shell redraws its
  -- prompt where it was. Nothing is cleared while the cursor writes output, without a change of
  -- size, or on the alternate screen.
  it('clears the prompt of a shell that redraws it after a resize #691', function()
    local function Ar(value)
      return osc133('A;redraw=' .. value)
    end
    local ps = osc133('P;k=s')
    local function prompt(value, input)
      return pre .. Ar(value) .. 'p$ ' .. B .. (input or 'cmd')
    end
    local function two_rows(value)
      return pre .. Ar(value) .. 'dir\r\n' .. ps .. '> ' .. B .. 'cmd'
    end
    local function next(first, second)
      return prompt(first) .. C .. '\r\nres\r\n' .. second .. 'q$ ' .. B .. 'c2'
    end
    local c90, x70 = ('c'):rep(90), ('x'):rep(70)
    local cleared = { 'out1', 'out2', '      Z' }
    local kept = { 'out1', 'out2', 'p$ cmdZ' }
    local cleared_next = { 'out1', 'out2', 'p$ cmd', 'res', '     Z' }
    local outputs = { 'o0', 'o1', 'o2', 'o3', 'o4', 'o5', 'o6', 'o7', 'o8', 'o9' }
    local wrapped_output = prompt('last', 'run') .. C .. '\r\n' .. ('w'):rep(85) .. '\r'
    -- Each case's output and its lines after the ending, `Z` by default. Each of its commands,
    -- `set columns=60` by default, resizes the terminal, after which its lines are as in `waits`,
    -- by default those at the end without the `Z`.
    local cases = {
      { prompt('1'), cleared },
      { two_rows('1'), { 'out1', 'out2', '', '     Z' } },
      { two_rows('last'), { 'out1', 'out2', 'dir', '     Z' } },
      { prompt('last'), cleared, cmds = { 'resize 5' } },
      { prompt('last', c90), { 'out1', 'out2', '', (' '):rep(13) .. 'Z' } },
      { prompt('last') .. C .. '\r\nres', { 'out1', 'out2', 'p$ cmd', 'resZ' } },
      { prompt('last'), kept, cmds = {} },
      { pre .. A .. 'p$ ' .. B .. 'cmd', kept },
      { prompt('0'), kept },
      { next('1', A), cleared_next },
      { pre .. osc133('N;redraw=1') .. 'p$ ' .. B .. 'cmd', cleared },
      { next('1', Ar('x')), cleared_next },
      { next('1', osc133('A;redrawn=0')), cleared_next },
      -- A secondary prompt after a command's output starts where the output ends.
      { next('1', ps), cleared_next },
      { pre .. osc133('A;redraw=1;redraw=0') .. 'p$ ' .. B .. 'cmd', cleared },
      -- A prompt taller than the screen.
      {
        pre .. Ar('1') .. 'p1\r\np2\r\np3\r\np4\r\np5\r\np6\r\np7$ ' .. B .. 'cmd',
        { 'out1', 'out2', '', '', '', '', '', '', '       Z' },
      },
      -- The alternate screen's prompt stays; the primary screen's is cleared while the alternate
      -- screen shows. The narrower alternate screen cuts off `edge`.
      { '\027[?1049h' .. Ar('1') .. 'p$ ' .. B .. 'cmd', { 'p$ cmdZ' } },
      {
        prompt('1') .. '\027[?1049h\027[1;70Hedge',
        cleared,
        waits = { {} },
        fin = '\027[?1049lZ',
      },
      -- A prompt on the alternate screen doesn't clear the output of the primary screen.
      {
        prompt('1') .. C .. '\r\nres\027[?1049h' .. Ar('1') .. '\027[1;70Hedge',
        { 'out1', 'out2', 'p$ cmd', 'resZ' },
        waits = { {} },
        fin = '\027[?1049lZ',
      },
      { prompt('1') .. '\0277\027[5;2H', cleared, fin = '\0278Z' },
      { '\027[?7l' .. prompt('1'), cleared },
      { prompt('1'), cleared, cmds = { 'set columns=100' } },
      { prompt('1'), cleared, cmds = { 'resize 8' } },
      { prompt('1', c90), { 'out1', 'out2', '', (' '):rep(13) .. 'Z' } },
      { two_rows('last'), { 'out1', 'out2', 'dir', '     Z' }, cmds = { 'resize 5' } },
      { two_rows('1'), { 'out1', 'out2', '', '     Z' }, cmds = { 'resize 5' } },
      -- The cursor in the prompt.
      { pre .. Ar('1') .. 'p$ ', { 'out1', 'out2', '   Z' } },
      -- Narrower, then wider again.
      {
        x70 .. '\r\n' .. Ar('1') .. 'p$ ' .. B .. 'cmd',
        { x70, '      Z' },
        cmds = { 'set columns=60', 'set columns=80' },
        waits = { { x70 }, { x70 } },
      },
      {
        ('o%d\r\n'):rep(10):format(0, 1, 2, 3, 4, 5, 6, 7, 8, 9) .. prompt('1'):sub(#pre + 1),
        vim.list_extend(outputs, { '      Z' }),
      },
      -- Output that wrapped onto the row where the prompt starts isn't part of the line that the
      -- shell redraws.
      {
        wrapped_output .. osc133('P') .. 'p$ ' .. B .. 'cmd',
        { 'out1', 'out2', 'p$ run', ('w'):rep(80), '      Z' },
      },
    }
    for _, case in ipairs(cases) do
      clear()
      command('resize 6')
      local term = open_term_with_input()
      api.nvim_chan_send(term, case[1])
      poke_eventloop()
      for k, cmd in ipairs(case.cmds or { 'set columns=60' }) do
        resize_to(term, cmd, (case.waits or {})[k] or without_z(case[2]))
      end
      api.nvim_chan_send(term, case.fin or 'Z')
      retry(nil, nil, function()
        eq(case[2], trimmed_lines(), vim.inspect(case[1]))
      end)
    end

    -- Rows with a mark below the cursor stay, as blank rows, so the rows above them that no longer
    -- fit go into history.
    clear()
    command('resize 6')
    local term = open_term_with_input()
    local a = ('a'):rep(80)
    api.nvim_chan_send(
      term,
      a:rep(2) .. a:sub(1, 30) .. '\r\n' .. Ar('1') .. 'p$ ' .. B .. '\r\n\r\n\027[2A\027[4G'
    )
    poke_eventloop()
    local narrower = { a:rep(2) .. a:sub(1, 30) }
    resize_to(term, 'set columns=60', narrower)
    api.nvim_chan_send(term, 'Z')
    retry(nil, nil, function()
      local lines = api.nvim_buf_get_lines(0, 0, -1, false)
      eq(
        vim.list_extend(vim.deepcopy(narrower), { '   Z', '', '' }),
        vim.tbl_map(function(line)
          return (line:gsub('%s+$', ''))
        end, lines)
      )
    end)

    -- A saved cursor on a cleared row keeps its column up to the new right edge, also through a
    -- later resize that clears nothing.
    clear()
    command('resize 6')
    term = open_term_with_input()
    api.nvim_chan_send(term, prompt('1') .. '\027[71G\0277\027[7G')
    poke_eventloop()
    resize_to(term, 'set columns=60', { 'out1', 'out2' })
    api.nvim_chan_send(term, C)
    resize_to(term, 'set columns=80', { 'out1', 'out2' })
    api.nvim_chan_send(term, '\0278Z')
    retry(nil, nil, function()
      eq({ 'out1', 'out2', (' '):rep(59) .. 'Z' }, trimmed_lines())
    end)

    -- Without a re-wrap, a cleared row loses the padding that a wide character that wrapped left at
    -- its end, so the line keeps the row's last column, which a later re-wrap keeps too.
    clear()
    command('resize 6')
    term = open_term_with_input()
    api.nvim_chan_send(term, prompt('1', ('c'):rep(76) .. '\239\188\144'))
    retry(nil, nil, function()
      eq({ 'out1', 'out2', 'p$ ' .. ('c'):rep(76) .. '\239\188\144' }, trimmed_lines())
    end)
    resize_to(term, 'resize 5', { 'out1', 'out2' })
    api.nvim_chan_send(term, '\027[3;1Hp$ \027[4;3Hzz' .. C)
    retry(nil, nil, function()
      eq({ 'out1', 'out2', 'p$' .. (' '):rep(80) .. 'zz' }, trimmed_lines())
    end)
    resize_to(term, 'set columns=100', { 'out1', 'out2', 'p$' .. (' '):rep(80) .. 'zz' })
  end)

  -- The rows of history that a resize clears for a shell that redraws its prompt lose their text in
  -- the buffer too, whether the buffer had them before the resize or not.
  it('clears the rows of a prompt in history after a resize #691', function()
    local tall = pre
      .. osc133('A;redraw=1')
      .. 'p1\r\np2\r\np3\r\np4\r\np5\r\np6\r\np7$ '
      .. B
      .. 'cmd'
    local before = { 'out1', 'out2', 'p1', 'p2', 'p3', 'p4', 'p5', 'p6', 'p7$ cmd' }
    local after = { 'out1', 'out2', '', '', '', '', '', '', '       Z' }
    for _, cmd in ipairs({ 'set columns=60', 'resize 8' }) do
      for _, refreshed in ipairs({ true, false }) do
        clear()
        command('resize 6')
        local term = open_term_with_input()
        if refreshed then
          api.nvim_chan_send(term, tall)
          retry(nil, nil, function()
            eq(before, trimmed_lines())
          end)
          resize_to(term, cmd, without_z(after))
        else
          -- The rows that go into history reach the buffer only when the terminal is refreshed,
          -- after the resize.
          exec_lua(function(chan, output, resize)
            vim.api.nvim_chan_send(chan, output)
            vim.cmd(resize)
            vim.cmd.redraw()
          end, term, tall, cmd)
          retry(nil, nil, function()
            eq(without_z(after), trimmed_lines(), cmd)
          end)
        end
        api.nvim_chan_send(term, 'Z')
        retry(nil, nil, function()
          eq(after, trimmed_lines(), cmd)
        end)
      end
    end

    -- With `redraw=last`, the cursor's line starts in history when the cursor's row continues it.
    -- The rows of the line that have no mark, here a command's output, stay.
    clear()
    command('resize 1')
    local term = open_term_with_input()
    local x100 = ('x'):rep(100)
    api.nvim_chan_send(
      term,
      'out\r\n' .. osc133('A;redraw=last') .. '$ ' .. B .. 'cmd' .. C .. x100 .. B
    )
    retry(nil, nil, function()
      eq({ 'out', '$ cmd' .. x100 }, trimmed_lines())
    end)
    resize_to(term, 'set columns=60', { 'out', '', x100:sub(1, 25) })
    api.nvim_chan_send(term, 'Z')
    retry(nil, nil, function()
      eq({ 'out', '', x100:sub(1, 25) .. 'Z' }, trimmed_lines())
    end)
  end)

  -- With `redraw=last`, a resize clears every row of the cursor's line that is in history, as
  -- libghostty-vt follows the line's wraps up through history (#765).
  it('clears all the rows in history of the line that a shell redraws #765', function()
    clear()
    command('resize 2')
    local term = open_term_with_input()
    local c77, d80, e80 = ('c'):rep(77), ('d'):rep(80), ('e'):rep(80)
    api.nvim_chan_send(
      term,
      'o1\r\n' .. osc133('A;redraw=last') .. 'p$ ' .. B .. c77 .. d80 .. e80 .. 'fff'
    )
    retry(nil, nil, function()
      eq({ 'o1', 'p$ ' .. c77 .. d80 .. e80 .. 'fff' }, trimmed_lines())
    end)
    resize_to(term, 'set columns=60', { 'o1' })
    api.nvim_chan_send(term, 'Z')
    retry(nil, nil, function()
      eq({ 'o1', '', '', '', '   Z' }, trimmed_lines())
    end)
  end)

  -- Rows that a taller window takes back from history keep their wraps, as libghostty-vt's rows
  -- keep theirs: widening joins their line again and drops the padding before a wide character
  -- that wrapped, and reverse wraparound (mode 45) goes from such a row to the end of the row
  -- above. A row that history keeps part of, or that a resize cleared, has no padding. Rows that
  -- a re-wrap cleared for a shell that redraws its prompt come back as lines of their own (#765).
  -- These results are Neovim master's, except where history keeps its width and, after ED 2,
  -- where Neovim master joins `p1` to the line that the top row continued (#890, see
  -- MAINTAIN.md) (#888).
  it('keeps the wraps of rows that a taller window takes back from history #888', function()
    local rep = string.rep
    local x40, x160, x280 = rep('x', 40), rep('x', 160), rep('x', 280)
    local prompt = 'o1\r\n'
      .. osc133('A;redraw=last')
      .. 'p$ '
      .. B
      .. rep('c', 77)
      .. rep('d', 80)
      .. rep('e', 80)
      .. 'fff'
    local blanks = { 'o1', '', '', '', '', 'out' }
    for _, case in ipairs({
      {
        'o1\r\n' .. x280,
        { 'o1', x280 },
        {
          { cmd = 'resize 5', want = { 'o1', x280 }, dsr = '\027[5;41R' },
          { cmd = 'set columns=100', want = { 'o1', x280 }, dsr = '\027[4;81R' },
        },
      },
      {
        'o1\r\n' .. x280,
        { 'o1', x280 },
        {
          { cmd = 'resize 5', want = { 'o1', x280 } },
          -- Z in the row's last column ends its wrap into the next row (#972).
          {
            send = '\027[?45h\027[3;1H\bZ',
            want = { 'o1', rep('x', 79) .. 'Z', rep('x', 200) },
          },
        },
      },
      {
        'o1\r\n' .. rep('x', 79) .. '字' .. rep('y', 200),
        { 'o1', rep('x', 79) .. '字' .. rep('y', 200) },
        {
          {
            cmd = 'resize 5',
            want = { 'o1', rep('x', 79) .. '字' .. rep('y', 200) },
            dsr = '\027[5;43R',
          },
          {
            cmd = 'set columns=100',
            want = { 'o1', rep('x', 79) .. '字' .. rep('y', 200) },
            dsr = '\027[4;82R',
          },
        },
      },
      {
        'o1\r\n' .. x280 .. '\027[H\027[2Jp1\r\nq1\r\nr1',
        { 'o1', x160, 'p1', 'q1', 'r1' },
        {
          { cmd = 'resize 5', want = { 'o1', x160, 'p1', 'q1', 'r1' } },
          { cmd = 'set columns=100', want = { 'o1', x160, 'p1', 'q1', 'r1' } },
        },
      },
      {
        prompt,
        { 'o1', 'p$ ' .. rep('c', 77) .. rep('d', 80) .. rep('e', 80) .. 'fff' },
        {
          { cmd = 'set columns=60', want = { 'o1' } },
          { send = C .. '\r\nout', want = blanks },
          { cmd = 'set columns=80', want = blanks },
          { cmd = 'resize 6', want = blanks },
          { cmd = 'set columns=40', want = blanks },
        },
      },
      -- At 40 columns the row of `x` comes back in two steps, and the half that history keeps
      -- in between has no padding. Neovim master has `x` on two lines from the first step.
      {
        'o1\r\n' .. rep('x', 79) .. '字\r\nA\r\nB',
        { 'o1', rep('x', 79) .. '字', 'A', 'B' },
        {
          { cmd = 'set columns=40', want = { 'o1', rep('x', 79) .. '字', 'A', 'B' } },
          { cmd = 'resize 3', want = { 'o1', rep('x', 79) .. '字', 'A', 'B' } },
          { cmd = 'resize 4', want = { 'o1', rep('x', 79) .. '字', 'A', 'B' } },
          { cmd = 'resize 6', want = { 'o1', rep('x', 79) .. '字', 'A', 'B' }, dsr = '\027[6;2R' },
          {
            cmd = 'set columns=100',
            want = { 'o1', rep('x', 79) .. '字', 'A', 'B' },
            dsr = '\027[4;2R',
          },
        },
      },
      -- A shorter window clears a prompt from its first row, in history, without a re-wrap, so
      -- the cleared rows keep their wraps, without the padding before the wide characters.
      {
        'o1\r\n'
          .. osc133('A;redraw=1')
          .. 'p$ '
          .. B
          .. rep('x', 76)
          .. '字'
          .. rep('y', 77)
          .. '字'
          .. rep('z', 70),
        { 'o1', 'p$ ' .. rep('x', 76) .. '字' .. rep('y', 77) .. '字' .. rep('z', 70) },
        {
          { cmd = 'resize 1', want = { 'o1' } },
          { send = 'Z' .. C .. '\r\nout', want = { 'o1', rep(' ', 232) .. 'Z', 'out' } },
          { cmd = 'resize 5', want = { 'o1', rep(' ', 232) .. 'Z', 'out' } },
          { cmd = 'set columns=100', want = { 'o1', rep(' ', 232) .. 'Z', 'out' } },
        },
      },
    }) do
      clear()
      command('resize 2')
      local term = open_term_with_input()
      api.nvim_chan_send(term, case[1])
      retry(nil, nil, function()
        eq(case[2], trimmed_lines(), case[1])
      end)
      for _, step in ipairs(case[3]) do
        if step.cmd then
          resize_to(term, step.cmd, step.want)
        else
          api.nvim_chan_send(term, step.send)
          retry(nil, nil, function()
            eq(step.want, trimmed_lines(), step.send)
          end)
        end
        -- The cursor report shows where the rows of the lines now break.
        if step.dsr then
          exec_lua('_G.input_data = ""')
          api.nvim_chan_send(term, '\027[6n')
          retry(nil, nil, function()
            eq(step.dsr, exec_lua('return _G.input_data'), step.cmd or step.send)
          end)
        end
      end
    end
  end)

  -- A selective erase (DECSED, DECSEL) ends the wraps that ED and EL end, except that a row whose
  -- last cell it keeps, a protected one, still wraps into the next row, so protected text that
  -- goes on into the next row stays one line, and the top row still continues the line in history
  -- while its first cell is protected. With nothing protected it acts as ED. Neovim master keeps
  -- every wrap on DECSED 1 and 2, so after a selective clear it joins text printed on separate
  -- rows, and ends the cursor row's on DECSED 0 and DECSEL, so there it splits protected text
  -- (#891).
  it('keeps protected text one line after a selective erase #891', function()
    local P1, P0 = '\027[1"q', '\027[0"q'
    local x80, x200, x300 = ('x'):rep(80), ('x'):rep(200), ('x'):rep(300)
    local across = '\027[H' .. ('x'):rep(75) .. P1 .. 'PPPPPQQQQQ' .. P0 .. ('y'):rep(50)
    local word = (' '):rep(75) .. 'PPPPPQQQQQ'
    for _, case in ipairs({
      { x200 .. '\027[2J\027[1;1Ha\027[2;1Hb', { 'a', 'b' } },
      { x200 .. '\027[?2J\027[1;1Ha\027[2;1Hb', { 'a', 'b' } },
      { across .. '\027[?2J', { word } },
      { across .. '\027[?1J', { word } },
      { across .. '\027[1;1H\027[?J', { word } },
      { across .. '\027[1;1H\027[?K', { word .. ('y'):rep(50) } },
      -- The row erased to its end no longer wraps into the protected text after it.
      { '\027[H' .. x80 .. P1 .. 'QQQ' .. P0 .. 'yyy\027[?2J', { '', 'QQQ' } },
      -- The top row continues the line whose first row went into history.
      { x300 .. '\027[?2J\027[1;1Ha', { x80, 'a' } },
      { x300 .. '\027[3;1H\027[?1J\027[1;1Ha', { x80, 'a', '', ' ' .. ('x'):rep(59) } },
      { x80 .. P1 .. 'QQQ' .. P0 .. ('y'):rep(197) .. '\027[?2J', { x80 .. 'QQQ' } },
    }) do
      clear()
      command('resize 3')
      local chan = open_term_with_input()
      wait_term_size(chan, 3, 80)
      api.nvim_chan_send(chan, case[1])
      for _, cols in ipairs({ 80, 100 }) do
        if cols ~= 80 then
          command('set columns=' .. cols)
          wait_term_size(chan, 3, cols)
        end
        retry(nil, nil, function()
          local got = api.nvim_buf_get_lines(0, 0, #case[2], false)
          for i, l in ipairs(got) do
            got[i] = l:gsub('%s+$', '')
          end
          eq(case[2], got, ('%s, %d columns'):format(vim.inspect(case[1]), cols))
        end)
      end
    end
  end)

  -- A line that went into history at another width comes back onto the screen whole, re-wrapped
  -- at the terminal's width, so it stays one buffer line. Neovim master re-wraps all of history at
  -- every width change instead (#980).
  it('takes a line back from history whole at its new width #980', function()
    local a, b = ('a'):rep(80), ('b'):rep(80)
    local lines = { 'o1', a, b, 'A', 'B' }
    for _, case in ipairs({
      { narrow = 'set columns=78', wide = 'set columns=80' },
      { narrow = 'vnew | wincmd p | vertical resize 1', wide = 'only' },
    }) do
      clear()
      command('resize 2')
      local term = open_term_with_input()
      resize_to(term, case.narrow, {})
      api.nvim_chan_send(term, 'o1\r\n' .. a .. '\r\n' .. b .. '\r\nA\r\nB')
      retry(nil, nil, function()
        eq(lines, trimmed_lines(), case.narrow)
      end)
      resize_to(term, case.wide, lines)
      resize_to(term, 'resize 5', lines)
      -- Each line is one row of the screen again: `o1` is on its first row and `b` on its third.
      api.nvim_chan_send(term, '\027[HZ\027[3;80HY')
      retry(nil, nil, function()
        eq({ 'Z1', a, ('b'):rep(79) .. 'Y', 'A', 'B' }, trimmed_lines(), case.narrow)
      end)
    end
  end)

  -- Rows that output pushes into history drop the oldest rows from a full history. After a resize
  -- that cleared the prompt, `out1` and `out2` go first, then the cleared row `p1`. Output that
  -- comes before the refresh that resizes the terminal comes before the resize, as in Neovim,
  -- since the program gets the new size only at that refresh (#758). The resize then clears the
  -- prompt and the output after it from the first of their rows that history keeps. A cleared row
  -- loses its text in the buffer too.
  it('clears the rows of history that a resize cleared when output drops others #691', function()
    local tall = pre
      .. osc133('A;redraw=1')
      .. 'p1\r\np2\r\np3\r\np4\r\np5\r\np6\r\np7$ '
      .. B
      .. 'cmd'
    local blank = { '', '', '', '', '', '', '', '', '' }
    for _, case in ipairs({
      { 2, 'resized', { '', 'n1', 'n2', 'n3', '', '', '', '', 'Z' } },
      { 3, 'resized', { 'n1', 'n2', 'n3', '', '', '', '', '', 'Z' } },
      { 2, 'same refresh', blank },
      { 3, 'same refresh', blank },
    }) do
      clear()
      command('set scrollback=3')
      command('resize 6')
      local term = open_term_with_input()
      api.nvim_chan_send(term, tall)
      retry(nil, nil, function()
        eq({ 'out1', 'out2', 'p1', 'p2', 'p3', 'p4', 'p5', 'p6', 'p7$ cmd' }, trimmed_lines())
      end)
      local output = '\027[Hn1\r\nn2\r\nn3\027[6H' .. ('\r\n'):rep(case[1]) .. 'Z'
      if case[2] == 'resized' then
        resize_to(term, 'set columns=60', { 'out1', 'out2' })
        api.nvim_chan_send(term, output)
      else
        exec_lua(function(chan, data)
          vim.cmd('set columns=60')
          vim.api.nvim_chan_send(chan, data)
        end, term, output)
        wait_term_size(term, 6, 60)
      end
      retry(nil, nil, function()
        local lines = api.nvim_buf_get_lines(0, 0, -1, false)
        for i, line in ipairs(lines) do
          lines[i] = line:gsub('%s+$', '')
        end
        eq(case[3], lines, ('%d pushes, %s'):format(case[1], case[2]))
      end)
    end
  end)

  -- A window that shows the rows of history that a resize clears redraws them.
  it('redraws the rows of a prompt in history that a resize clears #691', function()
    clear()
    local screen = Screen.new(30, 7)
    command('set laststatus=0')
    local term = api.nvim_open_term(0, {})
    local prompt = 'p1\r\np2\r\np3\r\np4\r\np5\r\np6\r\np7$ '
    api.nvim_chan_send(term, pre .. osc133('A;redraw=1') .. prompt .. B)
    feed('gg')
    screen:expect([[
      ^out1                          |
      out2                          |
      p1                            |
      p2                            |
      p3                            |
      p4                            |
                                    |
    ]])
    screen:try_resize(20, 7)
    screen:expect([[
      ^out1                |
      out2                |
                          |*5
    ]])
  end)

  -- RIS returns OSC 133's `redraw` option to `redraw=0`, the value a new terminal has, so a resize
  -- after it keeps the prompt of a shell that doesn't say that it redraws it. Neovim master's
  -- libghostty-vt sets `redraw=1` instead, so such a resize clears the prompt, and bash, which
  -- redraws only the last line of its prompt, loses the lines above it.
  it('keeps the prompt after RIS for a shell that does not say it redraws it #691', function()
    local output = '\027c' .. pre .. A .. 'p$ ' .. B .. 'cmd'
    for _, before in ipairs({ '', osc133('A;redraw=1') .. 'x\r\n', osc133('A;redraw=0') .. 'x\r\n' }) do
      clear()
      command('resize 6')
      local term = open_term_with_input()
      api.nvim_chan_send(term, before .. output)
      retry(nil, nil, function()
        eq({ 'out1', 'out2', 'p$ cmd' }, trimmed_lines())
      end)
      resize_to(term, 'set columns=60', { 'out1', 'out2', 'p$ cmd' })
      api.nvim_chan_send(term, 'Z')
      retry(nil, nil, function()
        eq({ 'out1', 'out2', 'p$ cmdZ' }, trimmed_lines(), vim.inspect(before))
      end)
    end
  end)

  -- When 'scrollback' dropped the first row of a prompt that the shell redraws, a resize clears the
  -- prompt from the oldest of its rows that history keeps. Neovim master's libghostty-vt clears it
  -- only from the first of the prompt's rows that it finds going up, the cursor's row, which
  -- leaves the others above the prompt that the shell redraws.
  it('clears a prompt whose first row history dropped from its oldest row left #691', function()
    clear()
    command('set scrollback=1')
    command('resize 6')
    local term = open_term_with_input()
    local output = { pre .. osc133('A;redraw=1') .. 'p0' }
    for i = 1, 20 do
      output[#output + 1] = ('\r\np%d'):format(i)
    end
    api.nvim_chan_send(term, table.concat(output))
    retry(nil, nil, function()
      eq({ 'p14', 'p15', 'p16', 'p17', 'p18', 'p19', 'p20' }, trimmed_lines())
    end)
    resize_to(term, 'set columns=60', {})
    api.nvim_chan_send(term, 'Z')
    retry(nil, nil, function()
      eq({ '', '', '', '', '', '', '   Z' }, trimmed_lines())
    end)
  end)

  -- As in libghostty-vt, DECBI and DECFI move the cursor a column, stopping only at the screen's
  -- edges. On the left or right margin inside the region, they shift the region's columns instead,
  -- as DECIC and DECDC at the left margin do. Both end a pending wrap without wrapping; DECBI
  -- doesn't wrap back with reverse wraparound, unlike xterm's.
  it('moves the cursor or shifts the columns with DECBI and DECFI #686', function()
    local abc, digits = 'abcdefghijklmnopqrstuvwxyz', '0123456789ABCDEFGHIJKLMNOP'
    local two = abc .. '\r\n' .. digits
    local three = two .. '\r\nthird'
    local margins = '\027[?69h\027[5;20s'
    expect_lines({
      { 'abc\0279X', { 'abc X' } },
      { 'abc\0276X', { 'abX' } },
      { two .. '\027[1;80H\0279X', { abc:sub(2) .. (' '):rep(54) .. 'X', digits:sub(2) } },
      { two .. '\027[1;1H\0276X', { 'X' .. abc, ' ' .. digits } },
      { 'abc\027[1;80H\0279\0279X', { 'c' .. (' '):rep(78) .. 'X' } },
      { 'abc\027[1;80Hz\0279X', { 'bc' .. (' '):rep(76) .. 'zX' } },
      { 'abc\027[1;80Hz\0276X', { 'abc' .. (' '):rep(75) .. 'Xz' } },
      -- Left and right margins at columns 5-20.
      {
        two .. margins .. '\027[1;20H\0279X',
        { 'abcdfghijklmnopqrstXuvwxyz', '012356789ABCDEFGHIJ KLMNOP' },
      },
      {
        two .. margins .. '\027[1;5H\0276X',
        { 'abcdXefghijklmnopqrsuvwxyz', '0123 456789ABCDEFGHIKLMNOP' },
      },
      { two .. margins .. '\027[1;10H\0279X', { 'abcdefghijXlmnopqrstuvwxyz', digits } },
      { 'abc' .. margins .. '\027[1;2H\0276X', { 'Xbc' } },
      { 'abc' .. margins .. '\027[1;1H\0276X', { 'Xbc' } },
      { two .. margins .. '\027[1;22H\0279X', { 'abcdefghijklmnopqrstuvXxyz', digits } },
      { two .. margins .. '\027[1;80H\0279X', { abc .. (' '):rep(53) .. 'X', digits } },
      -- Rows 2-3 as the region.
      { three .. '\027[2;3r\027[1;80H\0279X', { abc .. (' '):rep(53) .. 'X', digits, 'third' } },
      { three .. '\027[2;3r\027[1;1H\0276X', { 'X' .. abc:sub(2), digits, 'third' } },
      {
        three .. '\027[2;3r\027[2;80H\0279X',
        { abc, digits:sub(2) .. (' '):rep(54) .. 'X', 'hird' },
      },
      { three .. '\027[2;3r\027[2;1H\0276X', { abc, 'X' .. digits, ' third' } },
      {
        three .. margins .. '\027[2;3r\027[1;20H\0279X',
        { 'abcdefghijklmnopqrsXuvwxyz', digits, 'third' },
      },
      -- Reverse wraparound.
      { '\027[?45habc\027[1;80Hz\0276X', { 'abc' .. (' '):rep(75) .. 'Xz' } },
      { two .. margins .. '\027[?1045h\027[2;1H\0276X', { abc, 'X' .. digits:sub(2) } },
    })
    -- DECFI ends the wraps of the region's rows into the next rows and splits a wide character
    -- that wrapped into the left margin's column, as DECDC does, even when the region starts below
    -- the row that the wide character wrapped from; DECBI keeps the wraps, as DECIC does (#680,
    -- #592), and shifts that character away from the row's start, so the column it skipped stays
    -- (#975). The lines show which rows still continue a line, and still do after the terminal
    -- widens.
    local a79 = ('a'):rep(79)
    for _, case in ipairs({
      { ('a'):rep(85) .. '\027[1;80H\0279', { a79, ('a'):rep(4) } },
      { ('a'):rep(85) .. '\027[1;1H\0276', { ' ' .. a79 .. ' ' .. ('a'):rep(5) } },
      { a79 .. '漢b\027[1;80H\0279', { ('a'):rep(78), ' b' } },
      { a79 .. '漢b\027[1;1H\0276', { ' ' .. a79 .. ' 漢b' } },
      { a79 .. '漢bxyz\027[2;5r\027[2;80H\0279\027[r', { a79 .. '  bxyz' } },
      { a79 .. '漢bxyz\027[2;5r\027[2;1H\0276\027[r', { a79 .. '  漢bxyz' } },
    }) do
      expect_widened(case[1], case[2])
    end
    -- In a terminal one column wide, the cursor is on both margins, so each shifts the column; both
    -- still end the pending wrap, so `Y` doesn't wrap.
    for _, control in ipairs({ '\0276', '\0279' }) do
      clear()
      command('vnew | vertical resize 1')
      local term = api.nvim_open_term(0, {})
      api.nvim_chan_send(term, 'x' .. control .. 'Y')
      retry(nil, nil, function()
        eq({ 'Y', '' }, api.nvim_buf_get_lines(0, 0, 2, false), vim.inspect(control))
      end)
    end
  end)

  -- As in xterm and libghostty-vt, with left and right margins, LF, VT, FF, IND and NEL at the
  -- bottom margin, and RI at the top margin, scroll only with the cursor between the margins.
  -- Outside them nothing scrolls and the cursor stays on the margin row.
  it('scrolls only with the cursor between the left and right margins #687', function()
    local abc, digits = 'abcdefghijklmnopqrstuvwxyz', '0123456789ABCDEFGHIJKLMNOP'
    local x2 = '0X23456789ABCDEFGHIJKLMNOP'
    local bottom = abc .. '\r\n' .. digits .. '\027[?69h\027[5;20s\027[1;2r'
    local top = abc .. '\r\n' .. digits .. '\r\nthird\027[?69h\027[5;20s'
    local blanks = (' '):rep(14)
    for _, case in ipairs({
      -- Left and right of the margins at the bottom margin, rows 1-2.
      { bottom .. '\027[2;2H\nX', { abc, x2, '' } },
      { bottom .. '\027[2;2H\vX', { abc, x2, '' } },
      { bottom .. '\027[2;2H\fX', { abc, x2, '' } },
      { bottom .. '\027[2;2H\027DX', { abc, x2, '' } },
      { bottom .. '\027[2;2H\027EX', { abc, 'X123456789ABCDEFGHIJKLMNOP', '' } },
      { bottom .. '\027[20h\027[2;2H\nX', { abc, 'X123456789ABCDEFGHIJKLMNOP', '' } },
      { bottom .. '\027[2;22H\027DX', { abc, '0123456789ABCDEFGHIJKXMNOP', '' } },
      -- Left and right of the margins at the top margin, rows 1-3 and 2-3.
      { top .. '\027[1;2H\027MX', { 'aXcdefghijklmnopqrstuvwxyz', digits, 'third' } },
      { top .. '\027[1;22H\027MX', { 'abcdefghijklmnopqrstuXwxyz', digits, 'third' } },
      { top .. '\027[2;3r\027[2;2H\027MX', { abc, x2, 'third' } },
      -- Between the margins they scroll.
      {
        bottom .. '\027[2;6H\027DX',
        { 'abcd456789ABCDEFGHIJuvwxyz', '0123 X' .. blanks .. 'KLMNOP' },
      },
      {
        top .. '\027[2;3r\027[2;6H\027MX',
        { abc, '0123 X' .. blanks .. 'KLMNOP', 'thir456789ABCDEFGHIJ' },
      },
    }) do
      clear()
      local chan = api.nvim_open_term(0, { force_crlf = false })
      api.nvim_chan_send(chan, case[1])
      retry(nil, nil, function()
        eq(case[2], api.nvim_buf_get_lines(0, 0, #case[2], false), vim.inspect(case[1]))
      end)
    end
  end)

  -- As in xterm and libghostty-vt, ICH and DCH apply on rows outside the top and bottom margins;
  -- only the left and right margins limit them. IL still does nothing there.
  it('inserts and deletes characters outside the top and bottom margins #566', function()
    expect_lines({
      { fill .. '\027[2;3r\027[1;6H\027[2@', { '01234  56789ABCDEF', row, row } },
      { fill .. '\027[2;3r\027[1;6H\027[2P', { '01234789ABCDEF', row, row } },
      { fill .. '\027[1;2r\027[3;6H\027[2@', { row, row, '01234  56789ABCDEF' } },
      { fill .. '\027[1;2r\027[3;6H\027[2P', { row, row, '01234789ABCDEF' } },
      { fill .. '\027[2;3r' .. margins .. '\027[1;6H\027[2@', { '01234  567ABCDEF', row, row } },
      { fill .. '\027[2;3r' .. margins .. '\027[1;6H\027[2P', { '01234789  ABCDEF', row, row } },
      { fill .. '\027[2;3r\027[1;6H\027[LZ', { '01234Z6789ABCDEF', row, row } },
    })
  end)

  -- As in xterm, libghostty-vt and ECMA-48, IL and DL move the cursor to the left margin, which
  -- also clears a pending wrap. Outside the region they do nothing.
  it('moves the cursor to the left margin after IL and DL #573', function()
    local rows = '0123\r\n0123\r\n0123'
    expect_lines({
      { rows .. '\027[2;3H\027[LZ', { '0123', 'Z', '0123', '0123' } },
      { rows .. '\027[2;3H\027[MZ', { '0123', 'Z123', '', '' } },
      { rows .. '\027[?69h\027[2;10s\027[2;4H\027[LZ', { '0123', '0Z', '0123', ' 123' } },
      { rows .. '\027[?69h\027[2;10s\027[2;4H\027[MZ', { '0123', '0Z23', '0', '' } },
      { rows .. '\027[2;3r\027[1;3H\027[LZ', { '01Z3', '0123', '0123', '' } },
      { 'aaaa\r\n' .. ('x'):rep(80) .. '\027[LZ', { 'aaaa', 'Z', ('x'):rep(80), '' } },
    })
    -- In one column the cursor stays put, but the pending wrap is still cleared.
    for _, case in ipairs({ { '\027[L', { '', 'B', 'A' } }, { '\027[M', { '', 'B', '' } } }) do
      clear()
      chan = exec_lua(function()
        vim.cmd('vnew')
        vim.cmd('vertical resize 1')
        return vim.api.nvim_open_term(0, {})
      end)
      send('\027[2;1HA' .. case[1] .. 'B')
      retry(nil, nil, function()
        eq(case[2], api.nvim_buf_get_lines(0, 0, 3, false), vim.inspect(case[1]))
      end)
    end
  end)

  -- As DEC STD 070 lists, ICH and DCH (when they take effect), ECH, EL, ED, DECSEL and DECSED
  -- clear a pending wrap, so the next character overwrites the last column. ED 3 and unknown
  -- modes keep it. DECIC and DECDC apply ICH and DCH to each row of the region, and clear it too
  -- when they take effect, as libghostty-vt does.
  it('clears a pending wrap after editing and erasing #574', function()
    local wrapped = 'aaaa\r\n' .. ('x'):rep(80)
    local kept = { 'aaaa', ('x'):rep(80) .. 'Z', '' }
    local x79z = ('x'):rep(79) .. 'Z'
    local s79z = (' '):rep(79) .. 'Z'
    expect_lines({
      { wrapped .. '\027[@Z', { 'aaaa', x79z, '' } },
      { wrapped .. '\027[PZ', { 'aaaa', x79z, '' } },
      { wrapped .. '\027[XZ', { 'aaaa', x79z, '' } },
      { wrapped .. '\027[KZ', { 'aaaa', x79z, '' } },
      { wrapped .. '\027[1KZ', { 'aaaa', s79z, '' } },
      { wrapped .. '\027[2KZ', { 'aaaa', s79z, '' } },
      { wrapped .. '\027[JZ', { 'aaaa', x79z, '' } },
      { wrapped .. '\027[1JZ', { '', s79z, '' } },
      { wrapped .. '\027[2JZ', { '', s79z, '' } },
      { wrapped .. '\027[?KZ', { 'aaaa', x79z, '' } },
      { wrapped .. '\027[?1KZ', { 'aaaa', s79z, '' } },
      { wrapped .. '\027[?2KZ', { 'aaaa', s79z, '' } },
      { wrapped .. '\027[?JZ', { 'aaaa', x79z, '' } },
      { wrapped .. '\027[?1JZ', { '', s79z, '' } },
      { wrapped .. '\027[?2JZ', { '', s79z, '' } },
      -- Every cell of the row is protected from DECSEL.
      { 'aaaa\r\n\027[1"q' .. ('x'):rep(80) .. '\027[0"q\027[?2KZ', { 'aaaa', x79z, '' } },
      -- ICH and DCH inside left and right margins at columns 70-80.
      {
        'aaaa\r\n\027[?69h\027[70;80s\027[2;70H' .. ('x'):rep(11) .. '\027[@Z',
        { 'aaaa', (' '):rep(69) .. ('x'):rep(10) .. 'Z', '' },
      },
      {
        'aaaa\r\n\027[?69h\027[70;80s\027[2;70H' .. ('x'):rep(11) .. '\027[PZ',
        { 'aaaa', (' '):rep(69) .. ('x'):rep(10) .. 'Z', '' },
      },
      { wrapped .. "\027['}Z", { 'aaaa', x79z, '' } },
      { wrapped .. "\027['~Z", { 'aaaa', x79z, '' } },
      {
        'aaaa\r\n\027[?69h\027[70;80s\027[2;70H' .. ('x'):rep(11) .. "\027['}Z",
        { 'aaaa', (' '):rep(69) .. ('x'):rep(10) .. 'Z', '' },
      },
      {
        'aaaa\r\n\027[?69h\027[70;80s\027[2;70H' .. ('x'):rep(11) .. "\027['~Z",
        { 'aaaa', (' '):rep(69) .. ('x'):rep(10) .. 'Z', '' },
      },
      -- Outside the scroll region at rows 3-10, DECIC and DECDC are ignored.
      { 'aaaa\r\n\027[3;10r\027[2;1H' .. ('x'):rep(80) .. "\027['}Z", kept },
      { 'aaaa\r\n\027[3;10r\027[2;1H' .. ('x'):rep(80) .. "\027['~Z", kept },
      { wrapped .. '\027[3JZ', kept },
      { wrapped .. '\027[5KZ', kept },
      { wrapped .. '\027[5JZ', kept },
    })
  end)

  -- DEC STD 070 resets the Last Column Flag when ICH or DCH is executed, and says both are ignored
  -- when the cursor is outside the left and right margins. Like xterm, Nero keeps a pending wrap
  -- there. Neovim clears it for ICH (see MAINTAIN.md).
  it('keeps a pending wrap when ICH and DCH are ignored #574', function()
    local wrapped = 'aaaa\r\n\027[?69h\027[10;20s\027[2;21H' .. ('x'):rep(60)
    local kept = { 'aaaa', (' '):rep(20) .. ('x'):rep(60) .. (' '):rep(9) .. 'Z', '' }
    expect_lines({
      { wrapped .. '\027[@Z', kept },
      { wrapped .. '\027[PZ', kept },
    })
  end)

  -- As in xterm and Ghostty's documentation of these controls, a count of 0 acts as 1 for DCH,
  -- IL, DL, SU and SD. Neovim master ignores them (see MAINTAIN.md).
  it('acts on a count of 0 as on a count of 1 #684', function()
    local text = 'abcdef\r\nghijkl\r\nmnopqr\027[2;2H'
    expect_lines({
      { text .. '\027[0P', { 'abcdef', 'gijkl', 'mnopqr' } },
      { text .. '\027[0L', { 'abcdef', '', 'ghijkl', 'mnopqr' } },
      { text .. '\027[0M', { 'abcdef', 'mnopqr', '' } },
      -- In a region below the first row, so that the scrolled row stays on the screen.
      { text .. '\027[2r\027[0S', { 'abcdef', 'mnopqr', '' } },
      { text .. '\027[0T', { '', 'abcdef', 'ghijkl', 'mnopqr' } },
    })
  end)

  -- As DEC STD 070 lists and xterm and libghostty-vt do, LF, VT, FF, IND and NEL end a pending
  -- wrap also when the cursor stays on its row, so the next character overwrites the last column.
  -- So does RI, also when it scrolls the region at its top margin, as in DEC STD 070 and xterm.
  -- Neovim keeps the pending wrap there (see MAINTAIN.md).
  it('ends a pending wrap after a line feed or RI that keeps the cursor on its row #698', function()
    local x80, x79z = ('x'):rep(80), ('x'):rep(79) .. 'Z'
    local s79z = (' '):rep(79) .. 'Z'
    --- Sends `seq`, with `%d` replaced by the last row, to a new terminal of `width` columns
    --- without turning LF into CR LF, and waits until its first or last rows are `rows`.
    local function expect_rows(width, seq, last, rows)
      clear()
      local chan = exec_lua(function(w)
        if w then
          vim.cmd('vnew')
          vim.cmd('vertical resize ' .. w)
        end
        return vim.api.nvim_open_term(0, { force_crlf = false })
      end, width)
      api.nvim_chan_send(chan, seq:format(api.nvim_win_get_height(0)))
      retry(nil, nil, function()
        local got = last and api.nvim_buf_get_lines(0, -#rows - 1, -1, false)
          or api.nvim_buf_get_lines(0, 0, #rows, false)
        eq(rows, got, vim.inspect(seq))
      end)
    end
    -- At the bottom of the screen, which scrolls.
    for _, control in ipairs({ '\n', '\v', '\f', '\027D' }) do
      expect_rows(nil, '\027[%d;1H' .. x80 .. control .. 'Z', true, { '', x80, s79z })
    end
    -- On the screen's last row below the region, where nothing moves.
    for _, control in ipairs({ '\n', '\027D' }) do
      expect_rows(nil, '\027[1;10r\027[%d;1H' .. x80 .. control .. 'Z', true, { '', x79z })
    end
    -- On the screen's first row above the region, where nothing moves.
    expect_rows(nil, '\027[5;10r\027[1;1H' .. x80 .. '\027MZ', false, { x79z, '' })
    -- At the top of the region, which scrolls.
    expect_rows(nil, '\027[1;10r\027[1;1H' .. x80 .. '\027MZ', false, { s79z, x80 })
    -- A line feed and RI that move the cursor.
    expect_rows(nil, x80 .. '\nZ', false, { x80, s79z })
    expect_rows(nil, '\027[2;1H' .. x80 .. '\027MZ', false, { s79z, x80 })
    -- NEL's carriage return doesn't move the cursor on a terminal one column wide.
    expect_rows(1, '\027[%d;1HA\027EB', true, { '', 'A', 'B' })
  end)

  -- As DEC STD 070 lists and xterm and libghostty-vt do, BS and CR end a pending wrap also when the
  -- cursor can't move: on a row one column wide, such as in a terminal one column wide. HT keeps it
  -- (#574).
  it('ends a pending wrap after BS or CR that cannot move the cursor #739', function()
    for _, case in ipairs({
      { 'xY', { 'xY', '' } },
      { 'x\bY', { 'Y', '' } },
      { 'x\rY', { 'Y', '' } },
      { 'x\027[DY', { 'Y', '' } },
      { '\027[?45hx\bY', { 'Y', '' } },
      { 'x\tY', { 'xY', '' } },
    }) do
      clear()
      command('vnew | vertical resize 1')
      local term = api.nvim_open_term(0, {})
      api.nvim_chan_send(term, case[1])
      retry(nil, nil, function()
        eq(case[2], api.nvim_buf_get_lines(0, 0, 2, false), vim.inspect(case[1]))
      end)
    end
  end)

  -- As in xterm and libghostty-vt, insert mode shifts the row by the character's width.
  it('shifts by the width of a wide character in insert mode #568', function()
    expect_lines({
      { fill .. '\027[4h\027[2;3H漢', { row, '01漢23456789ABCDEF', row } },
      { fill .. '\027[4h\027[2;3H漢字', { row, '01漢字23456789ABCDEF', row } },
      { fill .. margins .. '\027[4h\027[2;6H漢', { row, '01234漢567ABCDEF', row } },
    })
  end)

  -- As in xterm and libghostty-vt, REP with no preceding character repeats nothing. REP before any
  -- printed character used to loop forever, so those cases run in a child process with a deadline.
  it('repeats nothing for REP with no preceding character #579', function()
    expect_lines({
      { 'ab\027c\027[3bZ', { 'Z', '', '' } },
    })
    local script = t.tmpname(false) .. '.lua'
    finally(function()
      os.remove(script)
    end)
    write_file(
      script,
      [[
        local out = {}
        for _, seq in ipairs({ '\027[3bZ', '\r\n\027[3bZ' }) do
          local buf = vim.api.nvim_create_buf(true, false)
          local chan = vim.api.nvim_open_term(buf, {})
          vim.api.nvim_chan_send(chan, seq)
          vim.wait(10000, function()
            return table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false)):find('Z') ~= nil
          end)
          table.insert(out, table.concat(vim.api.nvim_buf_get_lines(buf, 0, 2, false), '|'))
        end
        io.stdout:write(table.concat(out, ';'))
      ]]
    )
    local result = exec_lua(function(prog, path)
      local cmd = { prog, '--clean', '--headless', '-n', '-i', 'NONE', '-l', path }
      return vim.system(cmd, { text = true }):wait(20000)
    end, nvim_prog, script)
    eq({ code = 0, stdout = 'Z|;|Z' }, { code = result.code, stdout = result.stdout })
  end)

  -- As DECAWM defines and xterm and libghostty-vt do, nothing wraps without autowrap: a pending wrap
  -- is dropped, and a wide character that doesn't fit is not written and leaves the cursor in place.
  it('does not wrap with autowrap off #585', function()
    local last = (' '):rep(79) .. 'Z'
    expect_lines({
      { '\027[?7l\027[1;76H漢漢漢漢Z', { (' '):rep(75) .. '漢漢Z', '' } },
      { '\027[?7l\027[1;80H漢Z', { last, '' } },
      { '\027[1;80Ha\027[?7lbZ', { last, '' } },
      { '\027[1;80Ha\027[?7l漢Z', { last, '' } },
      { '\027[?7l\027[1;80H❤\027[0m\239\184\143Z', { last, '' } },
      { fill .. margins .. '\027[?7l\027[2;10H漢Z', { row, '012345678ZABCDEF', row } },
      { fill .. margins .. '\027[2;10Ha\027[?7lbZ', { row, '012345678ZABCDEF', row } },
      -- On the last row, the screen doesn't scroll.
      { 'top\027[999;80H\027[?7l漢\027[HX', { 'Xop' } },
      -- Turning autowrap back on before the next character wraps it.
      { '\027[1;80Ha\027[?7l\027[?7hbZ', { (' '):rep(79) .. 'abZ', '' } },
      -- Neovim shows a combining mark after a wide character that isn't written on the
      -- character before it (`x́Z`), and in insert mode it clears the last column of the right
      -- margin. The maintainer kept Nero's behavior: the program never sent `x́`, and insert
      -- mode makes room only for a character that is written (#585).
      { '\027[?7l\027[1;79Hx漢\204\129Z', { (' '):rep(78) .. 'xZ', '' } },
      { fill .. margins .. '\027[?7l\027[2;10H\027[4h漢', { row, row, row } },
    })
    -- The same when the mark arrives in a later read (#583).
    open_term()
    send('\027[?7l\027[1;79Hx漢')
    send('\204\129Z')
    retry(nil, nil, function()
      eq({ (' '):rep(78) .. 'xZ', '' }, api.nvim_buf_get_lines(0, 0, 2, false))
    end)
  end)

  -- As in xterm and libghostty-vt, REP prints the preceding character as text, so it wraps,
  -- shifts in insert mode and keeps to the margins as printed text does.
  it('prints REP as text #567', function()
    local e = ''
    expect_lines({
      { '\027[1;75Hab\027[10bZ', { (' '):rep(74) .. 'a' .. ('b'):rep(11) .. 'Z', e } },
      { '\027[1;80Ha\027[2bZ', { (' '):rep(79) .. 'aaaZ', e } },
      { 'a\027[200bZ', { ('a'):rep(201) .. 'Z', e, e } },
      { margins .. '\027[2;5Hab\027[10bZ', { e, '    abbbbb', '    bbbbbb', '    Z' } },
      {
        margins .. '\027[1;12Hab\027[70bZ',
        { (' '):rep(11) .. 'a' .. ('b'):rep(68) .. '    bbbZ', e },
      },
      { '0123456789\027[1;3H\027[4ha\027[2bZ', { '01aaaZ23456789' } },
      {
        margins .. '\027[2;1H0123456789AB\027[2;6H\027[4hx\027[2bZ',
        { e, '01234xxxZ5', '    AB' },
      },
      { '漢\027[2bZ', { '漢漢漢Z' } },
      { '\027[1;76H漢\027[2bZ', { (' '):rep(75) .. '漢漢漢Z', e } },
      { '0123456789\027[1;3H\027[4h漢\027[2bZ', { '01漢漢漢Z23456789' } },
      { margins .. '\027[2;5H漢\027[3bZ', { e, '    漢漢漢', '    漢Z' } },
      { '漢\027[1;80H\027[bZ', { '漢' .. (' '):rep(77) .. '漢Z', e } },
      { '\027[?7l\027[1;75Hab\027[10bZ', { (' '):rep(74) .. 'abbbbZ', e } },
      { '\027[?7l\027[1;76H漢\027[3bZ', { (' '):rep(75) .. '漢漢Z', e } },
    })
  end)

  -- REP repeats the last character printed as the screen shows it: with the combining marks that
  -- joined it, and in the character set it was printed with. Neovim repeats the character's
  -- code point alone, through the character set in use when REP runs, which shows `éeee` and
  -- `─qqq`. The maintainer kept Nero's behavior (#582).
  it('repeats the character as it is displayed #582', function()
    local acute = '\204\129'
    expect_lines({
      { 'e' .. acute .. '\027[3bZ', { ('e' .. acute):rep(4) .. 'Z' } },
      { 'ab\027[D\027[C' .. acute .. '\027[bZ', { 'a' .. ('b' .. acute):rep(2) .. 'Z' } },
      { '\027*0\027Nq\027[3bZ', { ('─'):rep(4) .. 'Z' } },
      { '\027(0q\027(B\027[3bZ', { ('─'):rep(4) .. 'Z' } },
    })
  end)

  -- As in xterm and libghostty-vt, an operation that changes only one cell of a wide character
  -- erases both, so that the row keeps the program's columns. `漢` takes 2 columns, and `m` sets
  -- the left and right margins to columns 1-10 after the text is printed.
  it('keeps wide characters whole #580', function()
    local m = '\027[?69h\027[1;10s'
    local a78 = ('a'):rep(78)
    local edge = 'aaaaaaaaa漢b'
    local cut = { (' '):rep(11) .. 'b', 'aaaaaaaaa' }
    expect_lines({
      -- Insertion pushing a wide character past the right edge or margin.
      { a78 .. '漢\027[1;1H\027[@', { ' ' .. a78 } },
      { a78 .. '漢\027[1;1H\027[4hx', { 'x' .. a78 } },
      { 'aaaaaaaa漢bb' .. m .. '\027[1;1H\027[@', { ' aaaaaaaa bb' } },
      { 'aaaaaaaa漢bb' .. m .. "\027[1;1H\027['}", { ' aaaaaaaa bb' } },
      -- Operations starting on the second half or ending on the first half.
      { '漢abc\027[1;2H\027[@', { '   abc' } },
      { '漢abc\027[1;2H\027[4hx', { ' x abc' } },
      { '漢abc\027[1;2H\027[P', { ' abc' } },
      { '漢abc\027[1;2H\027[X', { '  abc' } },
      { 'ab漢cd\027[1;1H\027[3X', { '    cd' } },
      { '漢abc\027[1;2H\027[K', { '' } },
      { '漢abc\027[1;1H\027[1K', { '  abc' } },
      { '漢abc\027[1;2H\027[J', { '' } },
      { '漢abc\027[1;1H\027[1J', { '  abc' } },
      { '漢abc\027[1;2H\027[?K', { '' } },
      { '漢abc\027[1;1H\027[?1K', { '  abc' } },
      { '漢abc\027[1;2H\027[?J', { '' } },
      { "漢abc\r\n漢abc\027[1;2H\027['}", { '   abc', '   abc' } },
      { "漢abc\r\n漢abc\027[1;2H\027['~", { ' abc', ' abc' } },
      -- A selective erase keeps a protected wide character whole.
      { '\027[1"q漢\027[0"qabc\027[1;2H\027[?K\027[1;5HZ', { '漢  Z' } },
      -- Text, REP and a wide character over one half.
      { '漢abc\027[1;1Hx', { 'x abc' } },
      { '漢abc\027[1;2Hx', { ' xabc' } },
      { 'ab漢cd\027[1;2Hb\027[b', { 'abb cd' } },
      { 'a漢bc\027[1;3H字', { 'a 字c' } },
      -- A wide character across the edge of the margins or of the deleted columns.
      { edge .. m .. '\027[1;1H\027[@', { ' aaaaaaaaa b' } },
      { edge .. m .. '\027[1;1H\027[P', { 'aaaaaaaa   b' } },
      { edge .. m .. '\027[1;1H\027[L', cut },
      { edge .. m .. '\027[T', cut },
      { '\r\n' .. edge .. m .. '\027[1;1H\027[M', { 'aaaaaaaaa', (' '):rep(11) .. 'b' } },
      { '\r\n' .. edge .. m .. '\027[S', { 'aaaaaaaaa', (' '):rep(11) .. 'b' } },
      { 'aaaa漢bb\027[?69h\027[6;20s\027[1;6H\027[L', { 'aaaa', (' '):rep(6) .. 'bb' } },
      -- Whole wide characters are kept.
      { '漢字ab\027[1;1H\027[78@', { (' '):rep(78) .. '漢' } },
      { '漢abc\027[1;1H\027[P', { ' abc' } },
    })
  end)

  -- As in xterm and libghostty-vt, a wide character that ends at the right edge or margin leaves
  -- the cursor on its second column. Text written there replaces the whole character (#580).
  it('leaves the cursor on the second column of a wide character at the edge #586', function()
    for _, case in ipairs({
      { '\027[1;79H漢\027[6n', '\027[1;80R' },
      { '\027[?7l\027[1;79H漢\027[6n', '\027[1;80R' },
      { '\027[?69h\027[1;10s\027[1;9H漢\027[6n', '\027[1;10R' },
      { '\027[1;80Ha\027[6n', '\027[1;80R' },
    }) do
      open_term()
      send(case[1])
      eq(case[2], take_input(), vim.inspect(case[1]))
    end
    expect_lines({
      { '\027[1;79H漢\bZ', { (' '):rep(78) .. 'Z' } },
      { '\027[1;79H漢\027[DZ', { (' '):rep(78) .. 'Z' } },
      { '\027[?7l\027[1;79H漢Z', { (' '):rep(79) .. 'Z' } },
      { '\027[1;79H漢Z', { (' '):rep(78) .. '漢Z', '' } },
    })
  end)

  -- As in libghostty-vt, a wide character that doesn't fit in the last column it can use, at the
  -- screen's edge or at a right margin, leaves that column empty when it wraps. The column used to
  -- keep the character that was there.
  it('clears the column that a wrapped wide character skips #570', function()
    local rows = ('0123456789ABCDEF\r\n'):rep(2) .. '0123456789ABCDEF'
    expect_lines({
      { ('x'):rep(80) .. '\027[1;80H漢', { ('x'):rep(79) .. '漢', '' } },
      {
        rows .. '\027[?69h\027[5;10s\027[2;10H漢',
        { '0123456789ABCDEF', '012345678 ABCDEF', '0123漢6789ABCDEF' },
      },
      -- A variation selector widens the character in the last column, which then wraps.
      { '\027[1;80H❤\027[m\239\184\143Z', { (' '):rep(79) .. '❤\239\184\143Z', '' } },
      -- The skipped column holds the second half of a wide character, so both halves are cleared.
      { '\027[1;79H字\027[1;80H漢', { (' '):rep(79) .. '漢', '' } },
    })
  end)

  -- As in libghostty-vt, a combining mark extends the character in the cell left of the cursor,
  -- or in the cell under it while a wrap is pending, as the screen shows it, and is dropped when
  -- that cell is empty. It used to extend the last character printed, even after the program had
  -- erased it or moved the cursor away.
  it('attaches a combining mark to the character left of the cursor #583', function()
    local acute = '\204\129'
    expect_lines({
      { 'e\027[m' .. acute .. 'Z', { 'e' .. acute .. 'Z' } },
      { '漢\027[m' .. acute .. 'Z', { '漢' .. acute .. 'Z' } },
      { '\027[1;80He\027[m' .. acute .. 'Z', { (' '):rep(79) .. 'e' .. acute .. 'Z', '' } },
      { '\027[1;79H漢\027[m' .. acute .. 'Z', { (' '):rep(78) .. '漢' .. acute .. 'Z', '' } },
      -- The character it followed was erased.
      { 'e\027c' .. acute .. 'Z', { 'Z' } },
      { 'e\027[2J\027[H' .. acute .. 'Z', { 'Z' } },
      { 'e\027[1G\027[K' .. acute .. 'Z', { 'Z' } },
      { 'e\027[D\027[X' .. acute .. 'Z', { 'Z' } },
      { 'ab\027[D\027[X\027[C' .. acute .. 'Z', { 'a Z' } },
      -- The cursor moved.
      { 'ab\027[D' .. acute .. 'Z', { 'a' .. acute .. 'Z' } },
      { 'ab\027[2D' .. acute .. 'Z', { 'Zb' } },
      { 'ab\r' .. acute .. 'Z', { 'Zb' } },
      -- The character moved.
      { 'ab\027[1G\027[@\027[3G' .. acute .. 'Z', { ' a' .. acute .. 'Z' } },
      -- REP repeats the last character printed, not the one the mark joined.
      { 'ab\027[D' .. acute .. '\027[bZ', { 'a' .. acute .. 'bZ' } },
      { 'ab\027[1G\027[@\027[3G' .. acute .. '\027[bZ', { ' a' .. acute .. 'bZ' } },
      -- With autowrap off, the cell under the cursor in the last column, which has text.
      {
        '\027[?7l\027[1;79Hpq\027[1;1Hz\027[1;80H' .. acute,
        { 'z' .. (' '):rep(77) .. 'pq' .. acute },
      },
    })
  end)

  -- As in libghostty-vt in grapheme cluster mode, which Neovim turns on, a character that takes
  -- no column and continues no cluster is dropped: it doesn't move the cursor and isn't kept in the
  -- line, and the character after it may still continue the cluster before it. Nero used to give
  -- most of them the six columns of the code Nvim draws for them, such as `<200b>`.
  it('drops a character that takes no column and continues no cluster #581', function()
    local acute = '\204\129'
    local zwsp = '\226\128\139'
    local dropped = table.concat({
      zwsp,
      '\226\128\142', -- U+200E LEFT-TO-RIGHT MARK
      '\226\128\170', -- U+202A LEFT-TO-RIGHT EMBEDDING
      '\226\129\166', -- U+2066 LEFT-TO-RIGHT ISOLATE
      '\239\187\191', -- U+FEFF ZERO WIDTH NO-BREAK SPACE
      '\216\156', -- U+061C ARABIC LETTER MARK
      '\243\160\128\129', -- U+E0001 LANGUAGE TAG
      '\227\133\164', -- U+3164 HANGUL FILLER
      '\225\133\160', -- U+1160 HANGUL JUNGSEONG FILLER
      '\194\133', -- U+0085, a control
    })
    local zwj = '\226\128\141'
    expect_lines({
      { 'a' .. dropped .. 'Z', { 'aZ' } },
      { dropped .. 'Z', { 'Z' } },
      -- Kept where it continues the cluster.
      { 'a' .. zwj .. 'Z', { 'a' .. zwj .. 'Z' } },
      { zwj .. 'Z', { 'Z' } },
      { 'a' .. zwsp .. acute .. 'Z', { 'a' .. acute .. 'Z' } },
      { zwsp .. acute .. 'Z', { 'Z' } },
      -- REP repeats the last character printed.
      { 'a' .. zwsp .. '\027[3bZ', { 'aaaaZ' } },
    })
    -- The same when the next character arrives in a later read.
    open_term()
    send('a' .. zwsp)
    send(acute .. 'Z')
    retry(nil, nil, function()
      eq({ 'a' .. acute .. 'Z' }, api.nvim_buf_get_lines(0, 0, 1, false))
    end)
  end)

  -- U+FE0E and U+FE0F ask for the text or the emoji style of the character before them. After a
  -- character that has no such style, such as `a` or U+1F600, they change nothing on the screen,
  -- and the line keeps them as the program printed them, as Neovim did before libghostty-vt, which
  -- drops them. A search then finds the text as in a file that holds it: `ab` doesn't match `a`,
  -- U+FE0F and `b`, but `a\Zb` does (#875).
  it('keeps a variation selector that changes nothing #875', function()
    local vs15, vs16 = '\239\184\142', '\239\184\143'
    local grin = '\240\159\152\128' -- U+1F600
    expect_lines({
      { 'a' .. vs16 .. 'Z', { 'a' .. vs16 .. 'Z' } },
      { 'a' .. vs15 .. 'Z', { 'a' .. vs15 .. 'Z' } },
      { grin .. vs15 .. 'Z', { grin .. vs15 .. 'Z' } },
      -- It takes no column.
      { 'a' .. vs16 .. 'b\027[3GX', { 'a' .. vs16 .. 'bX' } },
    })
    -- The window draws the `X` where the program put it.
    api.nvim_win_set_cursor(0, { 1, #('a' .. vs16 .. 'b') })
    eq(3, fn.wincol())
    eq({ 0, 0 }, fn.searchpos('ab', 'cnw'))
    eq({ 1, 1 }, fn.searchpos([[a\Zb]], 'cnw'))
    -- The same when it arrives in a later read.
    open_term()
    send('a')
    send(vs16 .. 'Z')
    retry(nil, nil, function()
      eq({ 'a' .. vs16 .. 'Z' }, api.nvim_buf_get_lines(0, 0, 1, false))
    end)
  end)
end)

describe('terminal resize', function()
  -- A wide character in a terminal one column wide takes one blank column, as in libghostty-vt,
  -- and the cursor goes on after it. Widening the terminal re-wraps the line.
  it('re-wraps a wide character printed one column wide #910', function()
    clear()
    local win = exec_lua(function()
      local buf = vim.api.nvim_create_buf(true, false)
      local config = { relative = 'editor', row = 0, col = 0, width = 1, height = 5 }
      return vim.api.nvim_open_win(buf, true, config)
    end)
    local chan = open_term_with_input()
    wait_term_size(chan, 5, 1)
    -- U+5B57, two columns wide, in UTF-8 bytes because PUC Lua 5.1 has no `\u{}` escape.
    api.nvim_chan_send(chan, '\229\173\151y')
    retry(nil, nil, function()
      eq({ ' y', '', '', '' }, api.nvim_buf_get_lines(0, 0, -1, true))
    end)
    api.nvim_win_set_config(win, { width = 23 })
    wait_term_size(chan, 5, 23)
    api.nvim_chan_send(chan, 'z')
    retry(nil, nil, function()
      eq({ ' yz', '', '', '', '' }, api.nvim_buf_get_lines(0, 0, -1, true))
    end)
  end)

  -- When lines rewrap, the blanks up to a cursor after a line's text rewrap with the line, as in
  -- libghostty-vt, so the next character goes as far after the text as it would have without the
  -- resize instead of replacing the line's last character. That holds for the cursor of the
  -- screen that isn't shown too.
  it('keeps the cursor after the text when lines rewrap #654', function()
    local text = ('0123456789'):rep(8)
    local text78 = text:sub(1, 78)
    for _, case in ipairs({
      -- Right after a 78-character line, which ends at the right edge when rewrapped.
      { text78, { 'set columns=39' }, 'X', { text78 .. 'X' } },
      { text78 .. '\027[C', { 'set columns=39' }, 'X', { text78 .. ' X' } },
      -- Column 71 of an empty line.
      { 'abc\r\n\027[71G', { 'set columns=39' }, 'X', { 'abc', (' '):rep(70) .. 'X' } },
      -- Waiting to wrap after 80 characters: the first resize moves the cursor one column right of
      -- the text, and the second keeps it there.
      {
        text,
        { 'set columns=39', 'set columns=40' },
        'X',
        { text .. 'X' },
      },
      -- The primary screen's cursor while mode 47 shows the alternate screen keeps its row, so
      -- what the program writes on the last row after leaving goes after the line's text instead
      -- of replacing it. That row continues the line, as erasing it keeps its wrap.
      {
        'a\r\nb\r\nc\r\nd\r\ne\r\n' .. text78 .. '\027[?47h',
        { 'set columns=39' },
        '\027[?47l\027[6;1H\027[2KX',
        { 'a', 'b', 'c', 'd', 'e', text78 .. 'X' },
      },
    }) do
      clear()
      command('resize 6')
      local chan = open_term_with_input()
      api.nvim_chan_send(chan, case[1])
      poke_eventloop()
      for _, cmd in ipairs(case[2]) do
        command(cmd)
        wait_term_size(chan, 6, api.nvim_win_get_width(0))
      end
      api.nvim_chan_send(chan, case[3])
      retry(nil, nil, function()
        local got = api.nvim_buf_get_lines(0, 0, #case[4], false)
        for i, line in ipairs(got) do
          got[i] = line:gsub('%s+$', '')
        end
        eq(case[4], got, vim.inspect(case))
      end)
    end
  end)

  -- As in libghostty-vt, ECH, DCH and DECDC end the wrap of each row they change, and IL, DL,
  -- SD, RI and SU in a region end the wraps where rows that weren't adjacent become adjacent, so
  -- widening the terminal doesn't join lines that the program separated.
  it('keeps lines apart that editing separated #680', function()
    local a80, b20 = ('a'):rep(80), ('b'):rep(20)
    local line = a80 .. b20
    for _, case in ipairs({
      { line, { line, '' } },
      { line .. '\027[1;10H\027[X', { ('a'):rep(9) .. ' ' .. ('a'):rep(70), b20 } },
      { line .. '\027[1;10H\027[P', { ('a'):rep(79), b20 } },
      { line .. "\027[1;10H\027['~", { ('a'):rep(79), ('b'):rep(19) } },
      { 'first\r\n' .. line .. '\027[3;1H\027[L', { 'first', a80, '', b20 } },
      { 'first\r\n' .. line .. '\027[2;1H\027[M', { 'first', b20, '' } },
      { line .. '\027[2;24r\027[T', { a80, '', b20 } },
      { line .. '\027[2;24r\027[2;1H\027M', { a80, '', b20 } },
      { 'first\r\n' .. line .. '\027[2;24r\027[S', { 'first', b20 } },
    }) do
      expect_widened(case[1], case[2])
    end
  end)

  -- A line feed at the bottom of a region ends the wrap of the row below the region, and the wrap
  -- of the region's new top row unless that row continues a line that went into history, so
  -- widening the terminal keeps the rows as printed. libghostty-vt's `index` ends neither: the
  -- resize then joins the row below the region to the blank row that the scroll added, dropping
  -- that row, and the row above the region to the region's new top row, which SU in the same region
  -- doesn't do (#683).
  it('keeps lines apart that a line feed in a region separated #683', function()
    local a80, b20 = ('a'):rep(80), ('b'):rep(20)
    local line = a80 .. b20
    local c81 = ('c'):rep(81)
    local third = line .. '\r\nthird\027[2;5r\027[5;1H'
    for _, case in ipairs({
      { 'first\r\n' .. line .. '\027[2;5r\027[5;1H\n', { 'first', b20 } },
      { 'first\r\n' .. line .. '\027[2;5r\027[5;1H' .. c81, { 'first', b20, '', c81 } },
      { 'r1\r\nr2\r\n' .. line .. '\027[2;3r\027[3;1H\n', { 'r1', a80, '', b20 } },
      { 'r1\r\nr2\r\n' .. line .. '\027[1;3r\027[3;1H\n', { 'r1', 'r2', a80, '', b20 } },
      { 'r1\r\nr2\r\n' .. line .. '\027[1;3r\027[S', { 'r1', 'r2', a80, '', b20 } },
      { third .. '\n', { a80, 'third' } },
      { third .. '\027D', { a80, 'third' } },
      { third .. '\027E', { a80, 'third' } },
      { third .. c81, { a80, 'third', '', c81 } },
      { line .. '\r\nthird\027[2;5r\027[S', { a80, 'third' } },
    }) do
      expect_widened(case[1], case[2])
    end
  end)

  -- A program that writes a row's last column and then goes to the next row with CR LF ends the
  -- line there, even where text wrapped from the row before, as ConPTY does when it repaints rows
  -- after a resize. Widening the terminal keeps the rows apart. libghostty-vt keeps the row's wrap
  -- and joins them (#972).
  it('keeps lines apart that a program wrote over a wrapped row #972', function()
    local a80, b20, x80 = ('a'):rep(80), ('b'):rep(20), ('x'):rep(80)
    local line = a80 .. b20
    for _, case in ipairs({
      { line .. '\027[H' .. x80 .. '\r\nY', { x80, 'Y' .. ('b'):rep(19) } },
      { line .. '\027[1;80HZ\027[2;1H', { ('a'):rep(79) .. 'Z', b20 } },
      -- Text that goes on past the last column wraps again.
      { line .. '\027[H' .. x80 .. 'Y', { x80 .. 'Y' .. ('b'):rep(19), '' } },
      -- Writes before the last column and line feeds (IND) keep the line.
      {
        line .. '\027[1;5HQ\027DR',
        { ('a'):rep(4) .. 'Q' .. ('a'):rep(75) .. ('b'):rep(5) .. 'R' .. ('b'):rep(14), '' },
      },
    }) do
      expect_widened(case[1], case[2])
    end
  end)

  -- Text that wraps on the screen's last row below a scroll region can't move down, so it goes on
  -- over the same row. Widening the terminal keeps that row apart from the row above it, which the
  -- text never reached. libghostty-vt marks the row as wrapping into the row below, so it joins
  -- the row with the next line printed there (#695).
  it('keeps a row apart that text wrapped on without leaving it #695', function()
    local wrapped = ('b'):rep(5) .. ('a'):rep(75)
    for _, case in ipairs({
      { '', { 'above', wrapped } },
      { '\027[r\027[%d;1H\nnext', { 'above', wrapped, 'next' } },
    }) do
      clear()
      local chan = open_term_with_input()
      local h = api.nvim_win_get_height(0)
      local seq = ('\027[1;10r\027[%d;1Habove\027[%d;1H'):format(h - 1, h)
        .. ('a'):rep(80)
        .. ('b'):rep(5)
        .. case[1]:format(h)
      api.nvim_chan_send(chan, seq)
      poke_eventloop()
      command('set columns=120')
      wait_term_size(chan, h, 120)
      retry(nil, nil, function()
        local got = api.nvim_buf_get_lines(0, 0, -1, false)
        for i, l in ipairs(got) do
          got[i] = l:gsub('%s+$', '')
        end
        local i --- @type integer?
        for k, l in ipairs(got) do
          if vim.startswith(l, 'above') then
            i = k
            break
          end
        end
        assert(i, vim.inspect(got))
        eq(case[2], vim.list_slice(got, i, i + #case[2] - 1), vim.inspect(case[1]))
      end)
    end
    -- With left and right margins, text that wraps right of the right margin on the region's bottom
    -- row can't move down either, as a line feed there doesn't scroll (#687), and goes on at the
    -- left margin of the same row.
    local y51 = ('y'):rep(51)
    expect_widened(
      'x1\r\nx2\r\nabove\r\nbelow\027[?69h\027[5;20s\027[1;3r\027[3;30H'
        .. y51
        .. 'ccc\027[?69l\027[r',
      { 'x1', 'x2', 'abovccc' .. (' '):rep(22) .. y51, 'below' }
    )
  end)

  -- As in libghostty-vt, the column that a wide character skipped when it wrapped isn't part of
  -- the line, so widening the terminal joins the rows without a blank there. The column becomes
  -- part of the line when it or the wide character is replaced by something else, the end of its
  -- row is erased or shifted, its row moves beside rows that a scroll within left and right
  -- margins shifted, or ECH, DCH or DECDC splits the wide character. A write of the column, the
  -- row's last, ends the line there (#972). It also becomes part of the line when the wide
  -- character no longer starts the next row, after EL erases it or ICH or DECIC shifts it, as it
  -- does after ECH; libghostty-vt drops the column then (#975). libghostty-vt also keeps it when
  -- the wide character's second half lands on the first half of an older wide character, which
  -- depends on what the row held before the wrap; Nero drops it there too (#592).
  it('drops the column that a wrapped wide character skipped #592', function()
    local a79 = ('a'):rep(79)
    local base = a79 .. '漢b'
    local x7, x8, a69 = ('x'):rep(7), ('x'):rep(8), ('a'):rep(69)
    local function margins(left)
      return ('%sxxxxxxxxxxxxxxx\r\nccc\027[?69h\027[%d;10s\027[1;3r\027[3;%dH\n\027[r\027[?69l'):format(
        base,
        left,
        left
      )
    end
    for _, case in ipairs({
      { base, { a79 .. '漢b' } },
      { a79 .. '漢' .. ('c'):rep(77) .. '字d', { a79 .. '漢' .. ('c'):rep(77) .. '字d' } },
      -- Something replaced the column or the wide character.
      { base .. '\027[1;80HZ', { a79 .. 'Z', '漢b' } },
      { base .. '\027[2;1HY', { a79 .. ' Y b' } },
      { base .. '\027[2;2HY', { a79 .. '  Yb' } },
      { base .. '\027[2;1H字', { a79 .. '字b' } },
      -- An intentional difference: libghostty-vt keeps a blank here.
      { '\027[2;1HQ字xyz\027[1;1H' .. base, { a79 .. '漢bxyz' } },
      -- The end of the row was erased or shifted.
      { base .. '\027[1;80H\027[K', { a79, '漢b' } },
      { base .. '\027[1;80H\027[@', { a79 .. ' 漢b' } },
      -- The next row changed after the wide character.
      { base .. '\027[2;2H\027[1K', { a79 .. '   b' } },
      { base .. '\027[2;1H\027[2K\027[2;3HY', { a79 .. '   Y' } },
      { base .. '\027[2;1H\027[@', { a79 .. '  漢b' } },
      { base .. 'xyz\027[2;3H\027[X', { a79 .. '漢 xyz' } },
      { base .. 'xyz\027[2;3H\027[P', { a79 .. '漢xyz' } },
      -- ECH, DCH and DECDC split the wide character, even when DECDC's region starts below the
      -- row that the wide character wrapped from. DECIC there shifts the wide character without
      -- splitting it, away from the row's start.
      { base .. 'xyz\027[2;1H\027[X', { a79 .. '   bxyz' } },
      { base .. 'xyz\027[2;1H\027[P', { a79 .. '  bxyz' } },
      { base .. "xyz\027[2;5r\027[2;1H\027['~\027[r", { a79 .. '  bxyz' } },
      { base .. "xyz\027[2;5r\027[2;1H\027['}\027[r", { a79 .. '  漢bxyz' } },
      -- The rows moved.
      { base .. 'xyz\027[1;1H\027[L', { '', a79 .. '漢bxyz' } },
      { base .. 'xyz\027[T', { '', a79 .. '漢bxyz' } },
      { '\027[1;3r\027[3;1H' .. base .. '\nEND\027[r', { '', '', a79 .. '漢b', 'END' } },
      -- A scroll within left and right margins at columns 3-10 leaves the wide character, and one
      -- at columns 2-10 shifts it.
      { margins(3), { 'aab' .. x7 .. a69 .. '漢c' .. (' '):rep(7) .. x8, 'cc' } },
      { margins(2), { 'a b' .. x7 .. a69 .. '  cc' .. (' '):rep(7) .. x8, 'c' } },
    }) do
      expect_widened(case[1], case[2])
    end
  end)

  -- As in libghostty-vt, a cursor on the column that a wrapped wide character skipped goes where
  -- the wide character goes when lines rewrap (#592).
  it('moves a cursor on the skipped column with the wide character #592', function()
    local a79 = ('a'):rep(79)
    local base = a79 .. '漢b'
    for _, case in ipairs({
      { base .. '\027[1;80H', 120, { a79 .. 'Z b' } },
      { base .. '\027[1;80H', 81, { a79 .. 'Z b' } },
      { base .. '\027[1;80H', 79, { a79 .. 'Z b' } },
      -- The cursor after the wide character.
      { base, 120, { a79 .. '漢bZ' } },
      { base, 81, { a79 .. '漢bZ' } },
      { base, 79, { a79 .. '漢bZ' } },
    }) do
      clear()
      local chan = open_term_with_input()
      local width = case[2]
      api.nvim_chan_send(chan, case[1])
      poke_eventloop()
      command('set columns=' .. width)
      wait_term_size(chan, api.nvim_win_get_height(0), width)
      local function lines()
        local got = api.nvim_buf_get_lines(0, 0, -1, false)
        for i, line in ipairs(got) do
          got[i] = line:gsub('%s+$', '')
        end
        return got
      end
      api.nvim_chan_send(chan, 'Z')
      retry(nil, nil, function()
        eq(case[3], vim.list_slice(lines(), 1, #case[3]), vim.inspect(case))
      end)
    end
  end)

  -- As in libghostty-vt, re-wrapping keeps a wide character whole: one that would start in the new
  -- last column goes to the next row and leaves that column as padding, which widening the
  -- terminal again drops (#593). The padding isn't part of the line, so the line's text stays the
  -- same. A cursor or saved cursor on either half of the character moves with it; on the left
  -- half, libghostty-vt leaves it on the padding instead (see MAINTAIN.md).
  it('keeps a wide character whole at the new right edge #593', function()
    local a39, a38 = ('a'):rep(39), ('a'):rep(38)
    for _, case in ipairs({
      { a39 .. '漢b', { 40 }, { a39 .. '漢b', 'END' } },
      -- Z written at the start of a row shows where the rows break.
      { a38 .. '漢漢b', { 39 }, { a38 .. ' Z 漢b', 'END' }, after = '\027[2;1HZ' },
      -- The padding takes a row more than the line's width needs.
      {
        a39 .. '漢' .. ('b'):rep(39),
        { 40 },
        { a39 .. '漢' .. ('b'):rep(38) .. 'Z', 'END' },
        after = '\027[3;1HZ',
      },
      -- The wide character fits.
      { a39 .. '漢b', { 41 }, { a39 .. '漢Z', 'END' }, after = '\027[2;1HZ' },
      { a39 .. '漢b', { 40, 80 }, { a39 .. '漢b', 'END' } },
      -- The cursor on the left half. Replacing the wide character makes the padding a blank of
      -- the line (#592).
      { a39 .. '漢b', { 40 }, { a39 .. ' Z b', 'END' }, cursor = '\027[1;40H', after = 'Z' },
      -- The saved cursor on the left half.
      {
        a39 .. '漢b',
        { 40 },
        { a39 .. ' Z b', 'END' },
        cursor = '\027[1;40H\0277\027[3;1H',
        after = '\0278Z',
      },
      -- The cursor on the right half.
      { a39 .. '漢b', { 40 }, { a39 .. '  Zb', 'END' }, cursor = '\027[1;41H', after = 'Z' },
    }) do
      clear()
      local chan = open_term_with_input()
      api.nvim_chan_send(chan, case[1] .. '\r\nEND' .. (case.cursor or ''))
      poke_eventloop()
      local function lines()
        local got = api.nvim_buf_get_lines(0, 0, -1, false)
        for i, line in ipairs(got) do
          got[i] = line:gsub('%s+$', '')
        end
        return got
      end
      for _, width in ipairs(case[2]) do
        command('set columns=' .. width)
        wait_term_size(chan, api.nvim_win_get_height(0), width)
      end
      if case.after then
        api.nvim_chan_send(chan, case.after)
      end
      retry(nil, nil, function()
        eq(case[3], vim.list_slice(lines(), 1, #case[3]), vim.inspect(case))
      end)
    end
  end)

  -- The alternate screen isn't re-wrapped, so narrowing it cuts its rows. As in libghostty-vt, a
  -- cut through a wide character clears the character, so no row is wider than the terminal
  -- (#711).
  it('clears a wide character that narrowing the alternate screen cuts #711', function()
    local a39, a38 = ('a'):rep(39), ('a'):rep(38)
    for _, case in ipairs({
      { a39 .. '漢b', 40, { a39, 'END' } },
      { a38 .. '漢漢b', 39, { a38, 'END' } },
      -- The wide character fits.
      { a39 .. '漢b', 41, { a39 .. '漢', 'END' } },
    }) do
      clear()
      local chan = api.nvim_open_term(0, {})
      -- A line on row 15 that the resize cuts shows that the resize happened.
      local marker = ('c'):rep(80)
      api.nvim_chan_send(chan, '\027[?1049h\027[H' .. case[1] .. '\r\nEND\027[15;1H' .. marker)
      poke_eventloop()
      command('set columns=' .. case[2])
      local function lines()
        local got = api.nvim_buf_get_lines(0, 0, -1, false)
        for i, line in ipairs(got) do
          got[i] = line:gsub('%s+$', '')
        end
        return got
      end
      retry(nil, nil, function()
        t.ok(vim.list_contains(lines(), marker:sub(1, case[2])), 'resized', vim.inspect(lines()))
      end)
      eq(case[3], vim.list_slice(lines(), 1, #case[3]), vim.inspect(case))
    end
  end)

  -- The cells after a line's text keep their place after it, up to the new right edge, and add no
  -- row, so a resize moves no text into history because of them. A row whose cells after its text
  -- were all erased with one background color, up to the right edge, keeps that color in the
  -- columns it gains (#722). Neovim master wraps those cells with the line, and gives new columns
  -- the default colors (see MAINTAIN.md).
  it('keeps the colors of the cells after a line #722', function()
    clear()
    local screen = Screen.new(40, 6)
    screen:add_extra_attr_ids({ Blue = { background = Screen.colors.Blue } })
    command('set termguicolors')
    local blue = '\027[48;2;0;0;255m'
    local el = 'abc\r\n' .. blue .. 'B\027[K\027[m\r\nEND'

    -- A row erased with EL after its text: narrowing cuts the color, and it comes back to the edge.
    local chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(chan, el)
    screen:try_resize(20, 6)
    screen:expect([[
      ^abc                 |
      {Blue:B                   }|
      END                 |
                          |*2
                          |
    ]])
    screen:try_resize(60, 6)
    screen:expect([[
      ^abc                                                         |
      {Blue:B                                                           }|
      END                                                         |
                                                                  |*2
                                                                  |
    ]])

    -- The same on the alternate screen, which isn't re-wrapped.
    command('enew')
    screen:try_resize(40, 6)
    chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(chan, '\027[?1049h\027[H' .. el)
    screen:try_resize(20, 6)
    screen:expect([[
      ^abc                 |
      {Blue:B                   }|
      END                 |
                          |*2
                          |
    ]])
    screen:try_resize(40, 6)
    screen:expect([[
      ^abc                                     |
      {Blue:B                                       }|
      END                                     |
                                              |*2
                                              |
    ]])

    -- Cells after the text that weren't erased to the edge keep their place, and the new columns
    -- have the default colors.
    command('enew')
    chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(chan, 'abc' .. blue .. '\027[3X\027[m\r\nEND')
    screen:try_resize(50, 6)
    screen:expect([[
      ^abc{Blue:   }                                            |
      END                                               |
                                                        |*3
                                                        |
    ]])

    -- A screen erased with a background, with text on its top row. Narrowing cuts the rows, so the
    -- text and the cursor stay where they were and nothing goes into history; widening gives the
    -- color back to the edge; a shorter screen drops the rows at the bottom, which have no text.
    command('enew')
    screen:try_resize(40, 6)
    chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(chan, blue .. '\027[2J\027[H\027[mhi')
    screen:try_resize(20, 6)
    screen:expect([[
      ^hi{Blue:                  }|
      {Blue:                    }|*4
                          |
    ]])
    api.nvim_chan_send(chan, 'X')
    screen:expect([[
      ^hiX{Blue:                 }|
      {Blue:                    }|*4
                          |
    ]])
    eq(5, api.nvim_buf_line_count(0))
    screen:try_resize(40, 6)
    screen:expect([[
      ^hiX{Blue:                                     }|
      {Blue:                                        }|*4
                                              |
    ]])
    screen:try_resize(40, 4)
    screen:expect([[
      ^hiX{Blue:                                     }|
      {Blue:                                        }|*2
                                              |
    ]])
    -- The window shows the same rows before the buffer drops the others.
    retry(nil, nil, function()
      eq(3, api.nvim_buf_line_count(0))
    end)
  end)

  -- The blanks a resize creates have the default colors, no attributes and no hyperlink, whatever
  -- pen the program last selected, as in libghostty-vt (#713): new columns and rows, the padding a
  -- wide character leaves at the new right edge (#593), the column where narrowing the alternate
  -- screen cuts a wide character (#711), and the columns past the old width of the lines that a
  -- taller screen takes back from history.
  it('gives the blanks a resize creates the default colors #713', function()
    clear()
    local screen = Screen.new(40, 6)
    command('set termguicolors')
    local pen = '\027[4;7;31;44m'

    local chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(chan, 'abc\r\nEND' .. pen)
    screen:try_resize(60, 6)
    screen:expect([[
      ^abc                                                         |
      END                                                         |
                                                                  |*4
    ]])
    screen:try_resize(40, 8)
    screen:expect([[
      ^abc                                     |
      END                                     |
                                              |*6
    ]])

    -- A hyperlink the program left open (OSC 8).
    command('enew')
    screen:try_resize(40, 6)
    chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(chan, 'abc\r\nEND\027]8;;http://example.test\027\\')
    screen:try_resize(60, 6)
    screen:expect([[
      ^abc                                                         |
      END                                                         |
                                                                  |*4
    ]])

    command('enew')
    screen:try_resize(80, 6)
    chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(chan, ('a'):rep(39) .. '漢b\r\nEND\027[H' .. pen)
    screen:try_resize(40, 6)
    -- In Normal mode the window shows `>` where the wide character doesn't fit, as in any buffer.
    screen:expect([[
      ^aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa{1:>}|
      漢b                                     |
      END                                     |
                                              |*3
    ]])
    -- Terminal mode shows the terminal's blank there.
    feed('i')
    screen:expect([[
      ^aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa |
      漢b                                     |
      END                                     |
                                              |*2
      {5:-- TERMINAL --}                          |
    ]])
    feed('<C-\\><C-N>')

    command('enew')
    screen:try_resize(80, 6)
    chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(chan, '\027[?1049h' .. ('a'):rep(39) .. '漢b\r\nEND' .. pen)
    screen:try_resize(40, 6)
    screen:expect([[
      ^aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa |
      END                                     |
                                              |*4
    ]])

    command('enew')
    screen:try_resize(40, 6)
    chan = api.nvim_open_term(0, {})
    local lines = {}
    for i = 1, 10 do
      lines[i] = 'L' .. i
    end
    api.nvim_chan_send(chan, table.concat(lines, '\r\n') .. pen)
    screen:try_resize(60, 12)
    screen:expect([[
      ^L1                                                          |
      L2                                                          |
      L3                                                          |
      L4                                                          |
      L5                                                          |
      L6                                                          |
      L7                                                          |
      L8                                                          |
      L9                                                          |
      L10                                                         |
                                                                  |*2
    ]])
  end)

  -- A line that a resize pushes into history whole, because none of its rows fit, goes there with
  -- every row it wrapped onto, as in libghostty-vt, whether the terminal gets shorter or narrower.
  it('keeps every row of a line that goes into history whole #732', function()
    local x150, y60, w60 = ('x'):rep(150), ('y'):rep(60), ('w'):rep(60)
    for _, case in ipairs({
      { x150 .. '\r\nr2\r\nr3\r\nr4', 'resize 3', { x150, 'r2', 'r3', 'r4' } },
      -- At 40 columns the last three lines need all 5 rows.
      {
        x150 .. '\r\n' .. y60 .. '\r\n' .. w60 .. '\r\nz',
        'set columns=40',
        { x150, y60, w60, 'z' },
      },
    }) do
      clear()
      command('resize 5')
      local chan = open_term_with_input()
      api.nvim_chan_send(chan, case[1])
      poke_eventloop()
      command(case[2])
      wait_term_size(chan, api.nvim_win_get_height(0), api.nvim_win_get_width(0))
      retry(nil, nil, function()
        local got = api.nvim_buf_get_lines(0, 0, -1, false)
        for i, line in ipairs(got) do
          got[i] = line:gsub('%s+$', '')
        end
        eq(case[3], got, case[2])
      end)
    end
  end)

  -- A line that has rows on the new screen keeps them there, and its rows above the top go into
  -- history at the new width. A line taken back from history is wrapped onto rows of the new
  -- width; if it needs more rows than are free, its first rows stay in history and the rest come
  -- back, as in libghostty-vt. The buffer keeps each line whole throughout.
  it('keeps every part of a line that a resize moves at the top #595', function()
    local a50, x60, l59 = ('a'):rep(50), ('x'):rep(60) .. 'END', 'L1' .. ('a'):rep(57)
    local rows = { 'r2', 'r3', 'r4', 'r5', 'r6' }
    for _, case in ipairs({
      -- The cursor is on the last row, so the line at the top doesn't fit at 40 columns.
      {
        5,
        a50 .. '\027[5;1HEND',
        { { cmd = 'set columns=40', want = { a50, '', '', '', 'END' } } },
      },
      {
        5,
        x60 .. '\r\nr2\r\nr3\r\nr4\r\nr5',
        { { cmd = 'set columns=40', want = { x60, 'r2', 'r3', 'r4', 'r5' } } },
      },
      -- `L1…` goes into history at 80 columns and needs 2 rows at 40; one row is free, then two.
      -- The cursor moves down with the rows that come back. Once the line's first row is back on
      -- the screen, `Z` printed at the top-left replaces `L`.
      {
        5,
        l59 .. '\r\n' .. table.concat(rows, '\r\n'),
        {
          -- Wait until the buffer has `L1…`, so the resize splits a line that the buffer shows.
          { want = { l59, unpack(rows) } },
          { cmd = 'set columns=40', want = { l59, unpack(rows) } },
          { cmd = 'resize 6', dsr = '\027[6;3R', want = { l59, unpack(rows) } },
          { cmd = 'resize 7', dsr = '\027[7;3R' },
          { send = '\027[HZ', want = { 'Z' .. l59:sub(2), unpack(rows) } },
        },
      },
      -- At width 1 a wide character becomes a blank (#593).
      {
        4,
        'ab\r\nEND\027[H',
        { { cmd = 'vnew | wincmd p | vertical resize 1', want = { 'ab', 'END' } } },
      },
      {
        4,
        '漢b\r\nEND\027[H',
        { { cmd = 'vnew | wincmd p | vertical resize 1', want = { ' b', 'END' } } },
      },
    }) do
      clear()
      command('set laststatus=0')
      command('resize ' .. case[1])
      local chan = open_term_with_input()
      api.nvim_chan_send(chan, case[2])
      poke_eventloop()
      for _, step in ipairs(case[3]) do
        if step.cmd then
          command(step.cmd)
          wait_term_size(chan, api.nvim_win_get_height(0), api.nvim_win_get_width(0))
        elseif step.send then
          api.nvim_chan_send(chan, step.send)
        end
        if step.dsr then
          exec_lua('_G.input_data = ""')
          api.nvim_chan_send(chan, '\027[6n')
          retry(nil, nil, function()
            eq(step.dsr, exec_lua('return _G.input_data'), step.cmd)
          end)
        end
        if step.want then
          retry(nil, nil, function()
            local got = api.nvim_buf_get_lines(0, 0, -1, false)
            for i, line in ipairs(got) do
              got[i] = line:gsub('%s+$', '')
            end
            eq(step.want, got, step.cmd or step.send or case[2])
          end)
        end
      end
    end
  end)

  -- A resize re-wraps lines with autowrap (DECAWM) off as with it on, so it cuts no text: a line
  -- printed with autowrap off wraps onto the next row when the terminal narrows, as in Neovim
  -- 0.13.0, and lines printed before autowrap was turned off keep their text, so each stays one
  -- line of the buffer (#685). Neovim master
  -- cuts every line, history included, to the new width while autowrap is off (see MAINTAIN.md).
  it('re-wraps lines with autowrap off #685', function()
    local d = {} --- @type string[]
    for i = 1, 9 do
      d[i] = tostring(i):rep(70)
    end
    for _, case in ipairs({
      -- Printed with autowrap off. At 60 columns each line takes two rows.
      {
        '\027[?7l' .. d[1] .. '\r\n' .. d[2],
        { d[1], d[2], '', '', '', '' },
        { d[1], d[2], '', '' },
        { '\027[2;71R', '\027[4;11R' },
      },
      -- Printed with autowrap on, with lines 1 to 3 in history, then autowrap turned off. Lines 4
      -- to 6 go into history at 60 columns and come back at 80.
      { table.concat(d, '\r\n') .. '\027[?7l', d, d, { '\027[6;71R', '\027[6;11R' } },
    }) do
      clear()
      command('resize 6')
      local chan = open_term_with_input()
      api.nvim_chan_send(chan, case[1])
      -- The cursor report after each step shows where the re-wrap put the cursor, after the last
      -- line's text.
      for _, step in ipairs({
        { nil, case[2], case[4][1] },
        { 'set columns=60', case[3], case[4][2] },
        { 'set columns=80', case[2], case[4][1] },
      }) do
        if step[1] then
          command(step[1])
          wait_term_size(chan, 6, api.nvim_win_get_width(0))
        end
        retry(nil, nil, function()
          local got = api.nvim_buf_get_lines(0, 0, -1, false)
          for i, line in ipairs(got) do
            got[i] = line:gsub('%s+$', '')
          end
          eq(step[2], got, step[1] or 'printed')
        end)
        exec_lua('_G.input_data = ""')
        api.nvim_chan_send(chan, '\027[6n')
        retry(nil, nil, function()
          eq(step[3], exec_lua('return _G.input_data'), step[1] or 'printed')
        end)
      end
    end
  end)

  --- Runs each case: in a window `case[1]` rows high, a terminal gets the output `case[2]`, then
  --- each step of `case[3]` runs a command (`cmd`) or sends output (`send`) and checks the cursor's
  --- reply to `CSI 6 n` (`dsr`) and the buffer's lines without trailing blanks (`want`).
  local function resize_cases(cases)
    for _, case in ipairs(cases) do
      clear()
      command('set laststatus=0')
      command('resize ' .. case[1])
      local chan = exec_lua(function()
        _G.input = {}
        return vim.api.nvim_open_term(0, {
          on_input = function(_, _, _, data)
            table.insert(_G.input, data)
          end,
        })
      end)
      api.nvim_chan_send(chan, case[2])
      poke_eventloop()
      for _, step in ipairs(case[3]) do
        if step.cmd then
          command(step.cmd)
        else
          api.nvim_chan_send(chan, step.send)
        end
        if step.dsr then
          -- Ask again until the reply comes after the resize.
          retry(nil, nil, function()
            exec_lua('_G.input = {}')
            api.nvim_chan_send(chan, '\027[6n')
            poke_eventloop()
            eq(step.dsr, table.concat(exec_lua('return _G.input')), step.cmd or step.send)
          end)
        end
        if step.want then
          retry(nil, nil, function()
            local got = api.nvim_buf_get_lines(0, 0, -1, false)
            for i, line in ipairs(got) do
              got[i] = line:gsub('%s+$', '')
            end
            eq(step.want, got, step.cmd or step.send)
          end)
        end
      end
    end
  end

  -- When the width changes, the cursor keeps as many rows below it as it had, less the rows that
  -- the re-wrap added above it, as in libghostty-vt's `resizeCols`: when the lines need fewer rows,
  -- blank rows go at the bottom, and lines from history don't come back above the cursor (#753).
  it('keeps the rows below the cursor when lines re-wrap #753', function()
    local hist = 'h1\r\nh2\r\nh3\r\nh4\r\nh5\r\nh6'
    local x100, bc = ('x'):rep(100), ('b'):rep(80) .. ('c'):rep(20)
    local prompt, a70 = '$ ' .. x100, ('a'):rep(70)
    -- A command line after Ctrl-L, with the cursor after its prompt, as Home leaves it.
    local home = hist .. '\027[H\027[2J' .. prompt .. '\027[1;3H'
    local wide = { 'h1', 'h2', prompt, '', '', '' }
    resize_cases({
      {
        4,
        home,
        {
          { cmd = 'set columns=120', dsr = '\027[1;3R', want = wide },
          {
            cmd = 'set columns=80',
            dsr = '\027[1;3R',
            want = { 'h1', 'h2', prompt, '', '' },
          },
        },
      },
      {
        4,
        hist .. '\r\n' .. prompt .. '\027[3;3H',
        {
          {
            cmd = 'set columns=120',
            dsr = '\027[3;3R',
            want = { 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', prompt, '' },
          },
        },
      },
      {
        3,
        'h1\r\nh2\r\n' .. bc .. '\r\nend\027[1;1H',
        { { cmd = 'set columns=120', dsr = '\027[1;1R', want = { 'h1', 'h2', bc, 'end', '' } } },
      },
      {
        2,
        'h1\r\nh2\r\n' .. bc .. '\027[1;1H',
        { { cmd = 'set columns=120', dsr = '\027[1;1R', want = { 'h1', 'h2', bc, '' } } },
      },
      -- The saved cursor moves with its row.
      {
        4,
        home .. '\0277\027[4;1H',
        {
          {
            cmd = 'set columns=120',
            dsr = '\027[4;1R',
            want = { 'h1', 'h2', prompt, '', '' },
          },
          { send = '\0278', dsr = '\027[2;3R' },
        },
      },
      -- The primary screen while the alternate screen is shown.
      {
        4,
        home .. '\027[?47h',
        { { cmd = 'set columns=120' }, { send = '\027[?47l', dsr = '\027[1;3R', want = wide } },
      },
      -- Narrowing moves `h2` into history; widening again leaves it there.
      {
        5,
        'h1\r\nh2\r\nh3\r\n' .. a70 .. '\r\nb\r\nc\027[3;1H',
        {
          {
            cmd = 'set columns=40',
            dsr = '\027[2;1R',
            want = { 'h1', 'h2', 'h3', a70, 'b', 'c' },
          },
          {
            cmd = 'set columns=80',
            dsr = '\027[2;1R',
            want = { 'h1', 'h2', 'h3', a70, 'b', 'c', '' },
          },
        },
      },
    })
  end)

  -- When the last line in history wraps, widening keeps all of it in history: the wraps counted
  -- are the screen's own, so the prompt keeps its row after Ctrl-L. libghostty-vt's `resizeCols`
  -- also counts the rows of that line that its re-wrap brings onto the screen, so it moves the
  -- prompt down under the end of the line (#845).
  it('keeps a wrapped history line in history when lines re-wrap #845', function()
    local x150, prompt = ('X'):rep(150), '$ ' .. ('x'):rep(100)
    local home = '\027[H\027[2J' .. prompt .. '\027[1;3H'
    resize_cases({
      {
        4,
        'h0\r\n' .. x150 .. '\r\ny\r\nz\r\nw\r\nv' .. home,
        {
          {
            cmd = 'set columns=120',
            dsr = '\027[1;3R',
            want = { 'h0', x150, prompt, '', '', '' },
          },
        },
      },
      {
        4,
        x150 .. '\r\ny\r\nz\r\nw\r\nv' .. home,
        { { cmd = 'set columns=120', dsr = '\027[1;3R', want = { x150, prompt, '', '', '' } } },
      },
    })
  end)

  -- A window's cursor shows where the user reads, which the program can't see, so a resize gives
  -- the program the same screen wherever it is. Neovim tracks the cursor of a window that
  -- doesn't follow the output as a libghostty-vt pin, which keeps a blank row under it: after
  -- `resize 5` with the cursor on row 9 the prompt goes into history and the program's cursor to
  -- `1;1`, and after `set columns=40` three rows go into history (#853).
  it('gives the program the same screen wherever a window cursor is #853', function()
    local x70 = ('x'):rep(70)
    for _, case in ipairs({
      { 'resize 5', 'p1\r\np2\r\n$ ', 3, '\027[3;3R', { 'p1', 'p2', '$', '', '' } },
      {
        'set columns=40',
        (x70 .. '\r\n'):rep(4) .. '$ ',
        5,
        '\027[9;3R',
        { x70, x70, x70, x70, '$', '' },
      },
    }) do
      -- The first row, a blank row below the prompt and the last row, which follows the output.
      for _, row in ipairs({ 1, 9, 10 }) do
        local desc = ('%s, window cursor on row %d'):format(case[1], row)
        clear()
        command('set laststatus=0')
        command('resize 10')
        local chan = exec_lua(function()
          _G.input = {}
          return vim.api.nvim_open_term(0, {
            on_input = function(_, _, _, data)
              table.insert(_G.input, data)
            end,
          })
        end)
        api.nvim_chan_send(chan, case[2])
        retry(nil, nil, function()
          eq(10, api.nvim_buf_line_count(0))
          eq('$ ', api.nvim_buf_get_lines(0, case[3] - 1, case[3], true)[1]:sub(1, 2))
        end)
        api.nvim_win_set_cursor(0, { row, 0 })
        command(case[1])
        local rows, cols = api.nvim_win_get_height(0), api.nvim_win_get_width(0)
        local function report(seq)
          exec_lua('_G.input = {}')
          api.nvim_chan_send(chan, seq)
          poke_eventloop()
          return table.concat(exec_lua('return _G.input'))
        end
        -- Wait until the terminal has the window's size: the cursor stops at its bottom-right
        -- corner.
        retry(nil, nil, function()
          eq(('\027[%d;%dR'):format(rows, cols), report('\0277\027[99;999H\027[6n\0278'), desc)
        end)
        retry(nil, nil, function()
          eq(case[4], report('\027[6n'), desc)
          local got = api.nvim_buf_get_lines(0, 0, -1, false)
          for i, line in ipairs(got) do
            got[i] = line:gsub('%s+$', '')
          end
          eq(case[5], got, desc)
        end)
      end
    end
  end)

  -- A taller window gives a cursor above the bottom row blank rows below it and takes nothing back
  -- from history, as libghostty-vt's `resizeWithoutReflow` adds rows with `grow()` unless the
  -- cursor is on the bottom row. It decides by the cursor's row before the resize, also when the
  -- width changes; the new rows add to the rows below the cursor that a width change keeps (#753).
  it('adds the rows of a taller window below a cursor above the bottom row #760', function()
    local abc = 'a\r\nb\r\nc\r\nd\r\ne'
    local x70 = ('x'):rep(70)
    local prompt = '$ ' .. ('x'):rep(100)
    local hist = 'h1\r\nh2\r\nh3\r\nh4\r\nh5\r\nh6\027[H\027[2J'
    local kept = { 'a', 'b', 'c', 'd', 'e', '', '', '' }
    for _, case in ipairs({
      { 3, abc .. '\027[1;1H', { { cmd = 'resize 6', dsr = '\027[1;1R', want = kept } } },
      { 3, abc .. '\027[2;1H', { { cmd = 'resize 6', dsr = '\027[2;1R', want = kept } } },
      {
        3,
        abc .. '\027[1;1H',
        { { cmd = 'resize 4', dsr = '\027[1;1R', want = { 'a', 'b', 'c', 'd', 'e', '' } } },
      },
      -- On the bottom row, the cursor takes lines back from history.
      {
        3,
        abc,
        { { cmd = 'resize 6', dsr = '\027[5;2R', want = { 'a', 'b', 'c', 'd', 'e', '' } } },
      },
      -- The saved cursor stays with its row.
      {
        3,
        abc .. '\027[3;2H\0277\027[1;1H',
        {
          { cmd = 'resize 6', dsr = '\027[1;1R', want = kept },
          { send = '\0278', dsr = '\027[3;2R' },
        },
      },
      -- The primary screen while the alternate screen is shown, by its own cursor.
      {
        3,
        abc .. '\027[1;1H\027[?1049h',
        { { cmd = 'resize 6' }, { send = '\027[?1049l', dsr = '\027[1;1R', want = kept } },
      },
      -- Wider and taller at once, and narrower and taller, with the cursor on a command line
      -- after Ctrl-L.
      {
        4,
        hist .. prompt .. '\027[1;3H',
        {
          {
            ui = { 120, 7 },
            dsr = '\027[1;3R',
            want = { 'h1', 'h2', prompt, '', '', '', '', '' },
          },
        },
      },
      {
        4,
        hist .. '$ ' .. x70 .. '\027[1;3H',
        {
          {
            ui = { 40, 7 },
            dsr = '\027[1;3R',
            want = { 'h1', 'h2', '$ ' .. x70, '', '', '', '' },
          },
        },
      },
    }) do
      clear()
      command('set laststatus=0')
      local screen
      if case[3][1].ui then
        screen = Screen.new(80, case[1] + 1)
      else
        command('resize ' .. case[1])
      end
      local chan = exec_lua(function()
        _G.input = {}
        return vim.api.nvim_open_term(0, {
          on_input = function(_, _, _, data)
            table.insert(_G.input, data)
          end,
        })
      end)
      api.nvim_chan_send(chan, case[2])
      poke_eventloop()
      for _, step in ipairs(case[3]) do
        local what = step.cmd or step.send or ('%dx%d'):format(step.ui[1], step.ui[2])
        if step.cmd then
          command(step.cmd)
        elseif step.ui then
          screen:try_resize(step.ui[1], step.ui[2])
        else
          api.nvim_chan_send(chan, step.send)
        end
        if step.dsr then
          -- Ask again until the reply comes after the resize.
          retry(nil, nil, function()
            exec_lua('_G.input = {}')
            api.nvim_chan_send(chan, '\027[6n')
            poke_eventloop()
            eq(step.dsr, table.concat(exec_lua('return _G.input')), what)
          end)
        end
        if step.want then
          retry(nil, nil, function()
            local got = api.nvim_buf_get_lines(0, 0, -1, false)
            for i, line in ipairs(got) do
              got[i] = line:gsub('%s+$', '')
            end
            eq(step.want, got, what)
          end)
        end
      end
    end
  end)

  -- When only the height changes, each row stays as it is, as libghostty-vt's
  -- `resizeWithoutReflow` keeps them: a row that continues a line and that a shell erased, with
  -- its prompt mark, so Ctrl-L at the prompt still moves the output into history (#756), and the
  -- padding that a wide character left at the right edge when it wrapped to the erased row (#761).
  it('keeps every row when only the height changes #761', function()
    local function xs(count)
      return ('x'):rep(count)
    end
    local erased = xs(81) .. '\r\027[K'
    -- U+FF0A is 2 columns wide.
    local wide = xs(79) .. '＊\r\027[K\027[2;5Hy'
    local prompt = '\027]133;P\027\\'
    local fin = 'Z\027[1;1HT'
    for _, case in ipairs({
      { 6, erased .. '\027[4;1Hc', 'resize 5', { 'T' .. xs(79), '', 'cZ', '' } },
      { 6, erased .. '\027[4;1Hc', 'resize 8', { 'T' .. xs(79), '', 'cZ', '', '', '', '' } },
      { 6, erased .. '\027[4;1Hc', 'resize 3', { xs(80) .. 'T', '', 'cZ' } },
      { 4, erased .. '\027[4;1Hc', 'resize 6', { 'T' .. xs(79), '', 'cZ', '', '' } },
      -- With the cursor on the erased row.
      { 6, erased .. '\027[4;1Hc\027[2;1H', 'resize 5', { 'T' .. xs(79) .. 'Z', '', 'c', '' } },
      -- The column that the wide character skipped stays a blank once EL erases the character
      -- (#975).
      { 6, wide, 'resize 5', { 'T' .. xs(78) .. '     yZ', '', '', '' } },
      { 6, wide .. '\027[4;1Hc', 'resize 3', { xs(79) .. ' T   y', '', 'cZ' } },
      {
        6,
        erased .. prompt .. '\027[4;1H',
        'resize 5',
        { xs(80), 'Z', '', '', '', '' },
        fin = '\027[H\027[2JZ',
      },
    }) do
      clear()
      command('set laststatus=0')
      command('resize ' .. case[1])
      local chan = exec_lua(function()
        _G.input = {}
        return vim.api.nvim_open_term(0, {
          on_input = function(_, _, _, data)
            table.insert(_G.input, data)
          end,
        })
      end)
      api.nvim_chan_send(chan, case[2])
      poke_eventloop()
      command(case[3])
      -- Wait until the terminal has the new height: the cursor stops at the bottom row.
      local rows = tonumber(case[3]:match('%d+'))
      retry(nil, nil, function()
        exec_lua('_G.input = {}')
        api.nvim_chan_send(chan, '\0277\027[99;1H\027[6n\0278')
        poke_eventloop()
        eq(('\027[%d;1R'):format(rows), table.concat(exec_lua('return _G.input')), case[3])
      end)
      api.nvim_chan_send(chan, case.fin or fin)
      retry(nil, nil, function()
        local got = api.nvim_buf_get_lines(0, 0, -1, false)
        for i, line in ipairs(got) do
          got[i] = line:gsub('%s+$', '')
        end
        eq(case[4], got, vim.inspect(case[2]) .. ' ' .. case[3])
      end)
    end
  end)

  -- A re-wrap keeps the empty line below a line whose last row is empty, such as a row that a shell
  -- erased when a long command line got shorter: a resize changes where lines break, not which
  -- lines exist. libghostty-vt loses one empty line there: its `reflowRow` skips the empty row
  -- before it adds the line break that ends the line, so the next empty line's break stands in
  -- for it (#761).
  it('keeps the empty line after a re-wrapped line whose last row is empty #761', function()
    local function xs(count)
      return ('x'):rep(count)
    end
    for _, case in ipairs({
      { { 40 }, { 'T' .. xs(79), '', 'cZ', '', '' } },
      { { 40, 80 }, { 'T' .. xs(79), '', 'cZ', '', '', '' } },
    }) do
      clear()
      command('set laststatus=0')
      command('resize 6')
      local chan = exec_lua(function()
        _G.input = {}
        return vim.api.nvim_open_term(0, {
          on_input = function(_, _, _, data)
            table.insert(_G.input, data)
          end,
        })
      end)
      api.nvim_chan_send(chan, xs(81) .. '\r\027[K\027[4;1Hc')
      poke_eventloop()
      for _, cols in ipairs(case[1]) do
        command('set columns=' .. cols)
        -- Wait until the terminal has the new width: the cursor stops at the right edge.
        retry(nil, nil, function()
          exec_lua('_G.input = {}')
          api.nvim_chan_send(chan, '\0277\027[1;999H\027[6n\0278')
          poke_eventloop()
          eq(
            ('\027[1;%dR'):format(cols),
            table.concat(exec_lua('return _G.input')),
            'columns=' .. cols
          )
        end)
      end
      api.nvim_chan_send(chan, 'Z\027[1;1HT')
      retry(nil, nil, function()
        local got = api.nvim_buf_get_lines(0, 0, -1, false)
        for i, line in ipairs(got) do
          got[i] = line:gsub('%s+$', '')
        end
        eq(case[2], got, table.concat(case[1], ','))
      end)
    end
  end)

  -- The alternate screen isn't re-wrapped, and a resize that keeps the width or makes it smaller
  -- keeps which rows continue the row above, as libghostty-vt's `resizeWithoutReflow` keeps them.
  -- So with reverse wraparound, a backspace at the start of such a row still goes back to the end
  -- of the row above. A wider row no longer reaches the right edge, so its wrap ends (#848).
  it('keeps which rows continue the row above on the alternate screen #848', function()
    local function xs(count)
      return ('x'):rep(count)
    end
    local x81 = xs(81)
    -- U+FF0A is 2 columns wide: it wraps to row 2 and leaves row 1's last column as padding.
    local wide = xs(79) .. '＊'
    for _, case in ipairs({
      { x81, { { 'resize 5', 5, 80 } }, { xs(79) .. 'Z', 'x', '', '', '' } },
      { x81, { { 'resize 8', 8, 80 } }, { xs(79) .. 'Z', 'x', '', '', '', '', '', '' } },
      { x81, { { 'set columns=40', 6, 40 } }, { xs(39) .. 'Z', 'x', '', '', '', '' } },
      {
        x81,
        { { 'set columns=40', 6, 40 }, { 'resize 5', 5, 40 } },
        { xs(39) .. 'Z', 'x', '', '', '' },
      },
      { wide, { { 'resize 5', 5, 80 } }, { xs(79) .. 'Z', '＊', '', '', '' } },
      { wide, { { 'set columns=40', 6, 40 } }, { xs(39) .. 'Z', '＊', '', '', '', '' } },
      -- The cut removes the padding column.
      { wide, { { 'set columns=79', 6, 79 } }, { xs(78) .. 'Z', '＊', '', '', '', '' } },
      { x81, { { 'set columns=100', 6, 100 } }, { xs(80), 'Z', '', '', '', '' } },
      { wide, { { 'set columns=100', 6, 100 } }, { xs(79), 'Z', '', '', '', '' } },
      {
        x81,
        { { 'set columns=40', 6, 40 }, { 'set columns=100', 6, 100 } },
        { xs(40), 'Z', '', '', '', '' },
      },
    }) do
      clear()
      command('set laststatus=0')
      command('resize 6')
      local chan = exec_lua(function()
        _G.input = {}
        return vim.api.nvim_open_term(0, {
          on_input = function(_, _, _, data)
            table.insert(_G.input, data)
          end,
        })
      end)
      api.nvim_chan_send(chan, '\027[?1049h\027[H' .. case[1] .. '\027[?45h')
      poke_eventloop()
      local what = {}
      for _, step in ipairs(case[2]) do
        command(step[1])
        what[#what + 1] = step[1]
        -- Wait until the terminal has the new size: the cursor stops at the bottom-right corner.
        retry(nil, nil, function()
          exec_lua('_G.input = {}')
          api.nvim_chan_send(chan, '\0277\027[99;999H\027[6n\0278')
          poke_eventloop()
          eq(
            ('\027[%d;%dR'):format(step[2], step[3]),
            table.concat(exec_lua('return _G.input')),
            step[1]
          )
        end)
      end
      api.nvim_chan_send(chan, '\r\bZ')
      retry(nil, nil, function()
        local got = api.nvim_buf_get_lines(0, 0, -1, false)
        for i, line in ipairs(got) do
          got[i] = line:gsub('%s+$', '')
        end
        eq(case[3], got, (case[1] == wide and 'wide ' or 'x81 ') .. table.concat(what, ', '))
      end)
    end
  end)

  -- A cursor whose row a resize moves into history, or off the top of the alternate screen, goes
  -- to the top-left, as in libghostty-vt. A pending wrap there becomes a move one column right.
  it('moves a cursor whose row goes into history to the top-left #733', function()
    local x60, x150 = ('x'):rep(60), ('x'):rep(150)
    local four = table.concat({ x60, x60, x60, x60 }, '\r\n')
    for _, case in ipairs({
      -- `abc` goes into history whole.
      { 'abc\r\n' .. four .. '\027[1;3H', '\027[1;3R', 'set columns=40', '\027[1;1R' },
      -- The first three rows of the `x` line go into history.
      { x150 .. '\r\nr2\r\nr3\r\nr4\027[1;5H', '\027[1;5R', 'set columns=30', '\027[1;1R' },
      -- `xyz` leaves a pending wrap at the right edge.
      { x150 .. '\r\nr2\r\nr3\r\nr4\027[1;78Hxyz', '\027[1;80R', 'set columns=30', '\027[1;2R' },
      -- The alternate screen gets shorter.
      {
        '\027[?1049h\027[Ha1\r\nb2\r\nc3\r\nd4\r\ne5\027[1;3H',
        '\027[1;3R',
        'resize 3',
        '\027[1;1R',
      },
    }) do
      clear()
      command('set laststatus=0')
      command('resize 5')
      local chan = exec_lua(function()
        _G.input = {}
        return vim.api.nvim_open_term(0, {
          on_input = function(_, _, _, data)
            table.insert(_G.input, data)
          end,
        })
      end)
      api.nvim_chan_send(chan, case[1])
      for i, want in ipairs({ case[2], case[4] }) do
        if i == 2 then
          command(case[3])
        end
        -- Ask again until the reply comes after the output, then after the resize.
        retry(nil, nil, function()
          exec_lua('_G.input = {}')
          api.nvim_chan_send(chan, '\027[6n')
          poke_eventloop()
          eq(want, table.concat(exec_lua('return _G.input')), case[3])
        end)
      end
    end
  end)

  -- The windows resize the terminal when its buffer is refreshed, after every window has its new
  -- size, as in Neovim. So the window changes of one command resize it once, to the final size,
  -- or not at all when the size ends where it started (#758).
  it('resizes the terminal once for the window changes before a refresh #758', function()
    local abc = 'a\r\nb\r\nc\027[1;2H'
    -- The blank row with a prompt mark is kept through a re-wrap (#756).
    local marked = ('x'):rep(100) .. '\027[6;1H\027]133;P\027\\\027[3;1H'
    local clear_z = '\027[H\027[2JZ'
    for _, case in ipairs({
      -- One row high, the cursor's row would go into history, the cursor to the top-left (#733).
      { 3, abc, { 'resize 1 | resize 3' }, 'Z', { 'aZ', 'b', 'c' } },
      { 3, abc, { 'resize 1', 'resize 3' }, 'Z', { 'a', 'b', 'Z' } },
      -- At 6 rows, narrowing keeps the marked row, so the first 40 columns go into history. Going
      -- to 4 rows at the same time first removes the blank rows at the bottom instead.
      { 6, marked, { 'set columns=40 | resize 4' }, clear_z, { 'Z', '', '', '' } },
      {
        6,
        marked,
        { 'set columns=40', 'resize 4' },
        clear_z,
        { ('x'):rep(40), 'Z', '', '', '' },
      },
    }) do
      clear()
      command('set laststatus=0')
      command('resize ' .. case[1])
      local chan = open_term_with_input()
      api.nvim_chan_send(chan, case[2])
      poke_eventloop()
      for _, cmd in ipairs(case[3]) do
        command(cmd)
        wait_term_size(chan, api.nvim_win_get_height(0), api.nvim_win_get_width(0))
      end
      api.nvim_chan_send(chan, case[4])
      retry(nil, nil, function()
        local got = api.nvim_buf_get_lines(0, 0, -1, false)
        for i, line in ipairs(got) do
          got[i] = line:gsub('%s+$', '')
        end
        eq(case[5], got, table.concat(case[3], ', '))
      end)
    end
  end)

  --- The top line of window `win`, the column of that line where the window starts showing it, and
  --- the line and column of its cursor. Not with `line('w0')`, which scrolls the window to its
  --- cursor.
  local function view_of(win)
    return exec_lua(function(w)
      local v = vim.api.nvim_win_call(w, vim.fn.winsaveview)
      return { v.topline, v.skipcol, v.lnum, v.col }
    end, win)
  end

  --- Checks that a window that shows a terminal scrolls through `spec.steps` as a window that shows
  --- a normal buffer with the same lines does. A resize doesn't change the terminal's lines, other
  --- than empty lines at their end (#971), so a window that doesn't follow the output keeps showing
  --- the text it showed, as the editor scrolls it as it scrolls any other window (#759, #956).
  ---
  --- `spec.setup(open)` makes the windows, and calls `open()` in the window under test, which opens
  --- the terminal and returns its channel, or gives the normal buffer the terminal's lines and the
  --- options that the terminal's window gets, and returns nil. The program writes `spec.output`,
  --- and `spec.view` sets the view of the window: a table for `winrestview()`, or a function. Each
  --- step is keys to feed, or a function that gets the channel or nil. After each step the terminal
  --- refreshes, and the normal buffer gets the changes of its lines. The steps change no line, other
  --- than empty lines at the end, unless `spec.lines` has the lines they end with. The window's
  --- views at its WinScrolled events, and the current window after the steps, are also the same;
  --- with `spec.leaves_window`, the steps end in another window.
  local function check_view_like_buffer(spec, what)
    local function set_view()
      if type(spec.view) == 'function' then
        spec.view()
      else
        fn.winrestview(vim.tbl_extend('keep', spec.view, { curswant = spec.view.col }))
      end
      return api.nvim_get_current_win(), fn.winnr()
    end
    local function run(step, chan)
      if type(step) == 'function' then
        step(chan)
      else
        feed(step)
      end
    end
    -- Records in `_G.scrolls` the view of window `w` at each WinScrolled event for it that changes
    -- its top line or the part of it scrolled off. Not the column that a 'nowrap' window starts at,
    -- which a terminal resize resets, as in Neovim (`resets horizontal scroll on resize #35331` in
    -- `window_spec.lua`).
    local function record_scrolls(w)
      exec_lua(function(tw)
        _G.scrolls = {}
        vim.api.nvim_create_autocmd('WinScrolled', {
          callback = function()
            if vim.v.event[tostring(tw)] then
              local v = vim.api.nvim_win_call(tw, vim.fn.winsaveview)
              local last = _G.scrolls[#_G.scrolls]
              if not (last and last[1] == v.topline and last[2] == v.skipcol) then
                table.insert(_G.scrolls, { v.topline, v.skipcol })
              end
            end
          end,
        })
      end, w)
    end

    clear()
    local chan, buf --- @type integer, integer
    spec.setup(function()
      chan = open_term_with_input()
      buf = api.nvim_get_current_buf()
      return chan
    end)
    api.nvim_chan_send(chan, spec.output)
    tt.refresh_term(chan)
    local lines = api.nvim_buf_get_lines(buf, 0, -1, true)
    local win, nr = set_view()
    record_scrolls(win)
    exec_lua(function(b)
      _G.changes = {}
      vim.api.nvim_buf_attach(b, false, {
        on_lines = function(_, _, _, first, last, new_last)
          local new = vim.api.nvim_buf_get_lines(b, first, new_last, true)
          table.insert(_G.changes, { first, last, new })
        end,
      })
    end, buf)
    local changes = {}
    for i, step in ipairs(spec.steps) do
      run(step, chan)
      tt.refresh_term(chan)
      changes[i] = exec_lua(function()
        local c = _G.changes
        _G.changes = {}
        return c
      end)
    end
    local view = view_of(win)
    local scrolls = exec_lua('return _G.scrolls')
    local current = fn.winnr()
    if spec.leaves_window then
      neq(nr, current, what .. ': current window')
    end
    local final = api.nvim_buf_get_lines(buf, 0, -1, true)
    if spec.lines then
      eq(spec.lines, final, what .. ': lines')
    else
      local function text(l)
        local last = #l
        while last > 0 and l[last] == '' do
          last = last - 1
        end
        return { unpack(l, 1, last) }
      end
      eq(text(lines), text(final), what .. ': lines')
    end

    clear()
    spec.setup(function()
      buf = api.nvim_get_current_buf()
      api.nvim_buf_set_lines(buf, 0, -1, true, lines)
      command('setlocal wrap smoothscroll nolist nonumber norelativenumber')
      command('setlocal signcolumn=no foldcolumn=0')
    end)
    local buf_win, buf_nr = set_view()
    eq(nr, buf_nr, what)
    record_scrolls(buf_win)
    for i, step in ipairs(spec.steps) do
      run(step, nil)
      poke_eventloop()
      -- In one call, as the terminal's refresh writes them, so that WinScrolled sees only the view
      -- after all of them.
      exec_lua(function(b, cs)
        for _, c in ipairs(cs) do
          vim.api.nvim_buf_set_lines(b, c[1], c[2], true, c[3])
        end
      end, buf, changes[i])
    end
    eq(final, api.nvim_buf_get_lines(buf, 0, -1, true), what .. ': lines of the normal buffer')
    eq(view, view_of(buf_win), what)
    eq(scrolls, exec_lua('return _G.scrolls'), what .. ': WinScrolled')
    eq(current, fn.winnr(), what .. ': current window')
  end

  -- What the program writes for the tests below: l1 to l20, two lines of 100 characters, x and y,
  -- and a prompt. In a window of 80 columns and 8 rows, lines 1 to 17 are history, and x, line 21,
  -- and y, line 22, take four rows of the screen above the prompt. A window whose cursor is on the
  -- last line follows the output instead, as in Neovim.
  local lines_output = (function()
    local alpha = ('0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ'):rep(3)
    local l = {}
    for i = 1, 20 do
      l[i] = 'l' .. i
    end
    table.insert(l, alpha:sub(1, 100))
    table.insert(l, alpha:sub(32, 131))
    table.insert(l, '$ ')
    return table.concat(l, '\r\n')
  end)()

  --- A `setup` for `check_view_like_buffer()` that makes the window under test 80 columns wide and
  --- `rows` rows high (default 8), with the options `opts` set, such as `'nowrap'` or
  --- `'wrap smoothscroll'`. With `layout` 'above', the window is below an empty one. With 'number',
  --- it is 8 rows high below a window of 14 rows that shows the terminal too, and has 'number', so
  --- that its text is 4 columns narrower than the terminal.
  local function lines_setup(opts, layout, rows)
    return function(open)
      command('set laststatus=0 scrolloff=0')
      if layout == 'above' then
        command('new | wincmd j')
      end
      if layout ~= 'number' then
        command('resize ' .. (rows or 8))
      end
      local chan = open()
      if layout == 'number' then
        command('split | wincmd j | setlocal number | resize 8')
        if chan then
          wait_term_size(chan, 14, 80)
        end
      end
      command('setlocal ' .. opts)
    end
  end

  -- A window that shows the terminal without following its output keeps its top line and its
  -- cursor on the text they were on through a resize, also on lines of history, where Neovim
  -- keeps them with `anchor_window_views()` as its lines re-wrap (#759). The editor scrolls the
  -- window to keep the cursor in view at the new width, as it scrolls any window (#947).
  it('keeps the view of a window on the same text through a resize #759', function()
    local alpha = '0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ'
    --- 100 characters of `alpha`, starting at character `shift`.
    local function line100(shift)
      return alpha:rep(3):sub(shift + 1, shift + 100)
    end
    local l = {}
    for i = 1, 7 do
      l[i] = 'l' .. i
    end
    -- At 80 columns and 8 rows, x, line 1, and the first row of y, line 2, are history.
    local in_history = line100(0) .. '\r\n' .. line100(31) .. '\r\n' .. table.concat(l, '\r\n')
    for _, case in ipairs({
      -- { rows, output, view, command }
      { 8, lines_output, { lnum = 21, col = 82 }, 'set columns=120' },
      { 8, lines_output, { topline = 21, skipcol = 80, lnum = 21, col = 82 }, 'set columns=120' },
      { 8, lines_output, { lnum = 22, col = 10 }, 'set columns=40' },
      { 8, lines_output, { lnum = 22, col = 10 }, 'set columns=40 | normal! zt' },
      { 8, lines_output, { lnum = 22, col = 10 }, 'set columns=60 | set columns=35' },
      -- The cursor ends below the window, which scrolls just enough to show it.
      { 8, lines_output, { lnum = 22, col = 70 }, 'set columns=20' },
      { 8, lines_output, { lnum = 21, col = 50 }, 'set columns=40' },
      { 8, lines_output, { topline = 21, skipcol = 80, lnum = 21, col = 85 }, 'set columns=40' },
      -- A window that gets taller.
      { 4, lines_output, { lnum = 21, col = 99 }, 'set columns=40 | resize 8' },
      -- Lines of history, which keep their text too.
      { 8, in_history, { lnum = 2, col = 50 }, 'set columns=40 | resize 10' },
      { 8, in_history, { lnum = 1, col = 85 }, 'set columns=40 | resize 12' },
    }) do
      for _, opts in ipairs({ 'nowrap', 'wrap nosmoothscroll', 'wrap smoothscroll' }) do
        check_view_like_buffer({
          setup = lines_setup(opts, nil, case[1]),
          output = case[2],
          view = case[3],
          steps = {
            function()
              command(case[4])
            end,
          },
        }, ('%s, %s: %s'):format(opts, vim.inspect(case[3]), case[4]))
      end
    end
  end)

  -- Through resizes, also back to the terminal's size, with or without a refresh in between, a
  -- window scrolls as a window that shows a normal buffer does. A scroll that the editor made to
  -- keep the cursor in view at another width stays, where Neovim undoes it with the re-wrap of
  -- the lines that needed it (#947, #956).
  it('scrolls a window through resizes as a window of a normal buffer #956', function()
    for _, case in ipairs({
      -- { top line, cursor, keys }
      { 17, { 22, 10 }, { ':set columns=40 | set columns=80<CR>' } },
      { 17, { 22, 10 }, { ':set columns=40 | set columns=80 | set columns=60<CR>' } },
      { 17, { 22, 10 }, { ':set columns=40 | set columns=80<CR>', ':set columns=60<CR>' } },
      { 17, { 22, 10 }, { ':set columns=40 | set columns=80<CR>2<C-E>5k' } },
      -- 5<C-E> moves the cursor to the last line, where a refresh makes the window follow the output,
      -- as in Neovim, until 3k moves the cursor up. The resize's refresh ends the first step, so
      -- that none is due before 3k, as one can be on a slow machine.
      {
        17,
        { 22, 10 },
        { ':set columns=40 | set columns=80<CR>', '5<C-E>3k:set columns=120<CR>' },
      },
      -- The cursor keeps the column that it moves to.
      { 17, { 22, 10 }, { ':set columns=40 | set columns=80<CR>3k', '3j' } },
      { 13, { 20, 10 }, { ':set columns=81 | set columns=80<CR>2j:set columns=120<CR>' } },
      { 17, { 22, 70 }, { ':set columns=30 | set columns=80<CR>' } },
      { 17, { 22, 70 }, { ':set columns=30<CR>', ':set columns=80<CR>' } },
      { 18, { 22, 70 }, { ':set columns=30 | set columns=80<CR>' } },
      { 17, { 21, 90 }, { ':set columns=40 | set columns=80<CR>' }, so = 2 },
      { 17, { 22, 10 }, { ':set columns=40 | set columns=20 | set columns=80<CR>' } },
      {
        17,
        { 21, 90 },
        { ':set columns=20 | call cursor(22, 11) | set columns=30 | set columns=80<CR>' },
      },
      {
        17,
        { 21, 90 },
        {
          ':set columns=20 | exe "normal! \\<lt>C-E>" | call cursor(22, 11)'
            .. ' | set columns=30 | set columns=80<CR>',
        },
      },
      -- A virtual line above y takes a row too.
      { 17, { 22, 10 }, { ':set columns=40 | set columns=80<CR>' }, virt_line = true },
      -- :redraw scrolls the window up to center the cursor, which moved above it.
      {
        22,
        { 22, 80 },
        { ':set columns=40 | call cursor(21, 1) | redraw | set columns=80<CR>' },
      },
      {
        21,
        { 22, 80 },
        { ':set columns=40 | call cursor(21, 1) | redraw | set columns=80<CR>' },
        so = 3,
      },
      -- A window narrower than the terminal, which is resized after the one above it.
      { 18, { 22, 10 }, { ':set columns=40 | set columns=80<CR>' }, layout = 'number' },
      -- And which starts its top line at its second row, through a refresh at each width.
      {
        21,
        { 22, 10 },
        { ':set columns=40<CR>', ':set columns=80<CR>' },
        layout = 'number',
        skipcol = 76,
      },
    }) do
      for _, opts in ipairs({ 'nowrap', 'wrap nosmoothscroll', 'wrap smoothscroll' }) do
        check_view_like_buffer({
          setup = lines_setup(opts, case.layout),
          output = lines_output,
          view = function()
            if case.so then
              command('set scrolloff=' .. case.so)
            end
            if case.virt_line then
              api.nvim_buf_set_extmark(0, api.nvim_create_namespace(''), 21, 0, {
                virt_lines = { { { 'virt' } } },
                virt_lines_above = true,
              })
            end
            fn.winrestview({
              topline = case[1],
              skipcol = case.skipcol,
              lnum = case[2][1],
              col = case[2][2],
              curswant = case[2][2],
            })
          end,
          steps = case[3],
        }, opts .. ': ' .. table.concat(case[3], ', '))
      end
    end
  end)

  -- A window that isn't current scrolls to its cursor after a resize, as the current window does
  -- (#956).
  it('scrolls a window that is not current to its cursor after a resize #956', function()
    for _, keys in ipairs({
      { ':set columns=20 | wincmd w<CR>' },
      { ':set columns=20<CR>', ':wincmd w<CR>' },
    }) do
      for _, opts in ipairs({ 'wrap nosmoothscroll', 'wrap smoothscroll' }) do
        check_view_like_buffer({
          setup = lines_setup(opts, 'above'),
          output = lines_output,
          view = { lnum = 22, col = 70 },
          steps = keys,
          leaves_window = true,
        }, opts .. ': ' .. table.concat(keys, ', '))
      end
    end

    -- A window narrower than the terminal, which wraps its lines.
    local alpha = ('0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ'):rep(3)
    local lens =
      { 5, 49, 5, 45, 5, 40, 5, 49, 5, 47, 5, 44, 5, 49, 5, 46, 5, 49, 5, 45, 49, 5, 47, 5 }
    local l = {}
    for i, len in ipairs(lens) do
      l[i] = ('L%02d'):format(i) .. alpha:sub(1, len - 3)
    end
    for _, opts in ipairs({ 'nosmoothscroll', 'smoothscroll' }) do
      check_view_like_buffer({
        setup = function(open)
          command('set laststatus=0 scrolloff=0 noequalalways')
          command('resize 8')
          local chan = open()
          command('vsplit | vertical resize 20 | setlocal wrap ' .. opts)
          if chan then
            wait_term_size(chan, 8, 59)
          end
        end,
        output = table.concat(l, '\r\n') .. '\r\n$ ',
        view = function()
          command('wincmd l | normal! G')
          command('wincmd h')
          api.nvim_win_set_cursor(0, { 21, 30 })
          command('normal! zz')
        end,
        steps = { ':vertical resize -3<CR>3j<C-W>l' },
      }, opts)
    end
  end)

  -- A resize that moves lines into history, or keeps lines that take more rows than the screen has,
  -- changes none of them, also in 132-column mode, so a window scrolls as a window that shows a
  -- normal buffer does (#956).
  it('scrolls a window as in a normal buffer when lines go into history #956', function()
    local long = ('0123456789'):rep(10)
    local l = {}
    for i = 1, 10 do
      l[i] = string.char(96 + i):rep(80)
    end
    for _, case in ipairs({
      -- { top line, cursor line, command }
      -- a to j fill the terminal's 80 columns, so at 20 each takes 4 rows.
      { 3, 4, 'set columns=20 | exe "normal! \\<lt>C-E>" | call cursor(5, 1) | redraw' },
      { 8, 9, 'set columns=20 | exe "normal! \\<lt>C-E>" | call cursor(10, 1) | redraw' },
      -- In 132-column mode the grid keeps its width.
      { 1, 4, 'set columns=40 | call cursor(5, 1) | redraw', deccolm = true },
    }) do
      -- Back to 80 columns in the same command, or after a refresh at the smaller width.
      for _, steps in ipairs({
        { ':' .. case[3] .. ' | set columns=80<CR>' },
        { ':' .. case[3] .. '<CR>', ':set columns=80<CR>' },
      }) do
        check_view_like_buffer({
          setup = function(open)
            command('set laststatus=0 scrolloff=0')
            command('resize 8')
            open()
            command('setlocal wrap ' .. (case.deccolm and 'nosmoothscroll' or 'smoothscroll'))
          end,
          output = case.deccolm and table.concat({
            '\027[?40h\027[?3hl1',
            'l2',
            'l3',
            'A' .. long:sub(2),
            'B' .. long:sub(2),
            'C' .. long:sub(2),
            '$ ',
          }, '\r\n') or table.concat(l, '\r\n') .. '\r\n$ ',
          view = { topline = case[1], lnum = case[2], col = 0 },
          steps = steps,
        }, table.concat(steps, ', '))
      end
    end
  end)

  -- A resize changes none of the lines that the screen keeps or moves into history, wherever the
  -- cursor is, and a taller screen only adds empty lines at the end, so a window scrolls as a window
  -- that shows a normal buffer does. Output that comes with the resize adds lines and drops lines of
  -- history, as it would without the resize (#956).
  it('scrolls a window as in a normal buffer when the screen changes size #956', function()
    for _, case in ipairs({
      -- { terminal rows, top line, cursor, columns }
      -- A to H each fill a row of 80 columns, and X five, line 9.
      { 7, 7, { 9, 80 }, 40 },
      -- With X's first row in history.
      { 5, 7, { 9, 0 }, 40 },
      -- And with its first two rows there.
      { 4, 8, { 9, 0 }, 30 },
      -- a to e fill rows of history and s1 to s6 rows of the screen, and the terminal's cursor is
      -- two rows above its last. A taller screen then adds rows below the cursor, and doesn't take
      -- e back from history (#760). 'splitkeep' keeps the top line when the window gets its height
      -- back.
      { 7, 1, { 5, 0 }, 40, grow = 9 },
      -- a to j each fill a row, and the cursor is on the prompt's row after the blanks of `lines`.
      { 7, 8, { 9, 0 }, 20, lines = '' },
      { 7, 8, { 9, 0 }, 20, lines = '\027[37C' },
      { 7, 8, { 9, 0 }, 20, lines = '\027[38C' },
      { 7, 8, { 9, 0 }, 20, lines = '\027[58C' },
      { 7, 8, { 9, 0 }, 20, lines = '\027[58C\0277\027[58D' },
      -- History holds 4 rows, and two lines that come with the command drop a and b from it.
      { 7, 8, { 9, 0 }, 20, lines = '', output = '\r\nX\r\nY' },
    }) do
      local l = {}
      if case.grow then
        for i = 1, 5 do
          l[i] = string.char(96 + i):rep(80)
        end
        for i = 1, 6 do
          table.insert(l, 's' .. i)
        end
        table.insert(l, '$ \027[2A')
      elseif case.lines then
        for i = 1, 10 do
          l[i] = string.char(96 + i):rep(80)
        end
        table.insert(l, '$ ' .. case.lines)
      else
        for i = 1, 8 do
          l[i] = string.char(64 + i):rep(80)
        end
        table.insert(l, ('0123456789'):rep(40))
        table.insert(l, '$ ')
      end
      local keys = ('set columns=%d%s | call cursor(%d, %d) | redraw'):format(
        case[4],
        case.grow and (' | resize %d'):format(case.grow) or '',
        case[3][1],
        case[3][2] + 1
      )
      local back = 'set columns=80' .. (case.grow and (' | resize %d'):format(case[1]) or '')
      local final --- @type string[]?
      if case.output then
        final = {}
        for i = 3, 10 do
          final[#final + 1] = string.char(96 + i):rep(80)
        end
        vim.list_extend(final, { '$ ', 'X', 'Y' })
      end
      for _, mode in ipairs({ 'nosmoothscroll', 'smoothscroll' }) do
        for _, refresh in ipairs(case.output and { false } or { false, true }) do
          local steps --- @type (string|function)[]
          if case.output then
            steps = {
              function(chan)
                if chan then
                  exec_lua(function(ch, output, cmd)
                    vim.api.nvim_chan_send(ch, output)
                    vim.cmd(cmd)
                  end, chan, case.output, keys .. ' | ' .. back)
                else
                  command(keys .. ' | ' .. back)
                end
              end,
            }
          elseif refresh then
            steps = { ':' .. keys .. '<CR>', ':' .. back .. '<CR>' }
          else
            steps = { ':' .. keys .. ' | ' .. back .. '<CR>' }
          end
          check_view_like_buffer({
            setup = function(open)
              command('set laststatus=0 scrolloff=0' .. (case.grow and ' splitkeep=topline' or ''))
              command('resize ' .. case[1])
              local chan = open()
              command('setlocal wrap ' .. mode .. (chan and case.output and ' scrollback=4' or ''))
            end,
            output = table.concat(l, '\r\n'),
            view = { topline = case[2], lnum = case[3][1], col = case[3][2] },
            steps = steps,
            lines = final,
          }, ('%d rows, %s: %s, refresh %s'):format(
            case[1],
            mode,
            keys,
            tostring(refresh)
          ))
        end
      end
    end
  end)
end)
describe('terminal mouse input', function()
  local screen --- @type test.functional.ui.screen
  local chan --- @type integer

  local function take_input()
    return exec_lua(function()
      local data = _G.input_data
      _G.input_data = ''
      return data
    end)
  end

  local function send(data)
    api.nvim_chan_send(chan, data)
    poke_eventloop()
  end

  --- Opens a terminal `width` columns wide, 250 by default, so that events can be past column
  --- 223, enters Terminal mode and sends `modes`.
  local function open_term(modes, width)
    -- No clipboard provider: a click that the editor handles must not paste the user's clipboard.
    clear({ args = { '--cmd', 'let g:loaded_clipboard_provider = 1' } })
    screen = Screen.new(width or 250, 8)
    command('set mouse=a mousemodel=extend')
    chan = exec_lua(function()
      _G.input_data = ''
      return vim.api.nvim_open_term(0, {
        on_input = function(_, _, _, data)
          _G.input_data = _G.input_data .. data
        end,
      })
    end)
    feed('i')
    poke_eventloop()
    send(modes)
  end

  --- Sends a mouse event at grid row `row` and column `col`. Returns the bytes that the program
  --- received and the mode afterwards.
  local function mouse(button, action, row, col, mods)
    api.nvim_input_mouse(button, action, mods or '', 0, row, col)
    poke_eventloop()
    return take_input(), api.nvim_get_mode().mode
  end

  --- The mouse modes that DECRQM reports set.
  local function set_modes()
    local query = ''
    for _, mode in ipairs({ 9, 1000, 1002, 1003, 1005, 1006, 1015 }) do
      query = query .. '\027[?' .. mode .. '$p'
    end
    send(query)
    local modes = {} --- @type integer[]
    for mode in take_input():gmatch('\027%[%?(%d+);1%$y') do
      table.insert(modes, tonumber(mode))
    end
    return modes
  end

  -- Compares the bytes of 19 mouse events with 6 sets of modifiers in 9 mouse modes with
  -- test/functional/fixtures/terminal_mouse.txt, recorded from Neovim. Set
  -- NVIM_TEST_RECORD_MOUSE to a file name to record the rows of the tested binary instead.
  it('encodes mouse events like Neovim in each mouse mode #538', function()
    local modes = {
      { 'x10-9', '\027[?9h' },
      { 'normal-1000', '\027[?1000h' },
      { 'button-1002', '\027[?1002h' },
      { 'any-1003', '\027[?1003h' },
      { 'sgr-1000', '\027[?1000h\027[?1006h' },
      { 'sgr-1002', '\027[?1002h\027[?1006h' },
      { 'sgr-1003', '\027[?1003h\027[?1006h' },
      { 'utf8-1000', '\027[?1000h\027[?1005h' },
      { 'urxvt-1000', '\027[?1000h\027[?1015h' },
    }
    -- { button, action, row, col }
    local events = {
      { 'left', 'press', 1, 2 },
      { 'left', 'drag', 2, 5 },
      { 'left', 'release', 2, 5 },
      { 'right', 'press', 3, 7 },
      { 'right', 'release', 3, 7 },
      { 'middle', 'press', 0, 0 },
      { 'middle', 'release', 0, 0 },
      { 'wheel', 'up', 1, 1 },
      { 'wheel', 'down', 1, 1 },
      { 'wheel', 'left', 1, 1 },
      { 'wheel', 'right', 1, 1 },
      { 'x1', 'press', 1, 1 },
      { 'x1', 'release', 1, 1 },
      { 'x2', 'press', 1, 1 },
      { 'x2', 'release', 1, 1 },
      { 'move', '', 4, 9 },
      { 'left', 'press', 2, 240 },
      { 'left', 'release', 2, 240 },
      { 'move', '', 5, 100 },
    }
    local mods = { '', 'S', 'C', 'A', 'D', 'SC' }

    local function escape(s)
      return (
        s:gsub('[%z\1-\32"\\\127-\255]', function(c)
          return c == '\027' and '\\e' or ('\\x%02x'):format(c:byte())
        end)
      )
    end

    local rows = {} --- @type string[]
    for _, mode in ipairs(modes) do
      open_term(mode[2])
      for _, m in ipairs(mods) do
        for _, ev in ipairs(events) do
          local data, vim_mode = mouse(ev[1], ev[2], ev[3], ev[4], m)
          local row = ('%s %s %s %s %d,%d "%s"'):format(
            mode[1],
            m == '' and '-' or m,
            ev[1],
            ev[2] == '' and '-' or ev[2],
            ev[3],
            ev[4],
            escape(data)
          )
          if vim_mode ~= 't' then
            row = row .. ' ' .. vim_mode
            feed([[<C-\><C-N>i]])
            poke_eventloop()
          end
          table.insert(rows, row)
        end
      end
    end

    local record = os.getenv('NVIM_TEST_RECORD_MOUSE')
    if record then
      write_file(record, table.concat(rows, '\n') .. '\n')
      return
    end

    local expected = {} --- @type string[]
    local fixture = t.paths.test_source_path .. '/test/functional/fixtures/terminal_mouse.txt'
    for line in assert(io.lines(fixture)) do
      if line ~= '' and not vim.startswith(line, '#') then
        table.insert(expected, line)
      end
    end
    eq(#expected, #rows)
    local diff = {} --- @type string[]
    for i, row in ipairs(rows) do
      if row ~= expected[i] then
        table.insert(diff, ('expected %s, got %s'):format(expected[i], row))
      end
    end
    eq({}, diff)
  end)

  -- Neovim reports every mode set that the program set and has not reset, sends no reports
  -- after rows 1 and 2 although it keeps the click, encodes row 5 in the default format and
  -- keeps an old mode in rows 7 to 9.
  it('follows xterm when a program sets conflicting mouse modes #548', function()
    -- Resetting any tracking mode turns tracking off, so the editor handles the click.
    for _, modes in ipairs({
      '\027[?1003h\027[?1000h\027[?1003l',
      '\027[?1000h\027[?1003h\027[?1000l',
    }) do
      open_term(modes)
      eq({}, set_modes())
      eq({ '', 'nt' }, { mouse('left', 'press', 1, 6) })
    end

    -- Setting a tracking mode or a format selects it. Resetting the selected format restores
    -- the default (X10), and resetting another format does nothing.
    for _, case in ipairs({
      { '\027[?1000h\027[?1003h', { 1003 }, '\027[MC\'"\027[M \'"' },
      { '\027[?1000h\027[?1006h\027[?1015h\027[?1015l', { 1000 }, '\027[M \'"' },
      { '\027[?1000h\027[?1006h\027[?1015h\027[?1006l', { 1000, 1015 }, '\027[32;7;2M' },
      { '\027[?1000h\027[?1015h\027[?1006h', { 1000, 1006 }, '\027[<0;7;2M' },
    }) do
      open_term(case[1])
      eq(case[2], set_modes())
      eq({ case[3], 't' }, { mouse('left', 'press', 1, 6) })
    end

    -- An event uses the modes selected when it happens, even if the program reset and set the
    -- same modes since the previous event.
    for _, case in ipairs({
      {
        '\027[?1000h\027[?1003h\027[?1006h',
        '\027[<35;3;2M',
        '\027[?1003l\027[?1003h\027[?1000h',
        '',
        '\027[<0;7;2M',
      },
      {
        '\027[?1003h\027[?1000h\027[?1006h',
        '',
        '\027[?1000l\027[?1000h\027[?1003h',
        '\027[<35;6;2M',
        '\027[<35;7;2M\027[<0;7;2M',
      },
      {
        '\027[?1003h\027[?1015h\027[?1006h',
        '\027[<35;3;2M',
        '\027[?1006l\027[?1006h\027[?1015h',
        '\027[67;6;2M',
        '\027[67;7;2M\027[32;7;2M',
      },
    }) do
      open_term(case[1])
      eq(case[2], (mouse('move', '', 1, 2)))
      send(case[3])
      eq(case[4], (mouse('move', '', 1, 5)))
      eq(case[5], (mouse('left', 'press', 1, 6)))
    end
  end)

  -- Neovim reports 1016 as recognized and sends SGR-Pixels reports.
  it('ignores SGR-Pixels mode 1016 #551', function()
    open_term('\027[?1003h\027[?1016h')
    send('\027[?1016$p')
    eq('\027[?1016;0$y', take_input())
    eq({ 1003 }, set_modes())
    eq({ '\027[MC#"\027[M #"', 't' }, { mouse('left', 'press', 1, 2) })
  end)

  -- A press is reported after a motion report to its cell, which is left out if the last report
  -- was in that cell. Nvim itself drops motion within one cell before it reaches the terminal.
  it('reports motion once per cell, again after a mode or size change', function()
    open_term('\027[?1003h\027[?1006h')
    eq('\027[<35;3;2M', (mouse('move', '', 1, 2)))
    eq('\027[<0;3;2M', (mouse('left', 'press', 1, 2)))
    eq('\027[<0;3;2m', (mouse('left', 'release', 1, 2)))
    -- Setting the selected modes again keeps the last reported cell.
    send('\027[?1003h\027[?1006h')
    eq('\027[<0;3;2M', (mouse('left', 'press', 1, 2)))
    eq('\027[<0;3;2m', (mouse('left', 'release', 1, 2)))
    send('\027[?1015h')
    eq('\027[67;3;2M\027[32;3;2M', (mouse('left', 'press', 1, 2)))
    eq('\027[35;3;2M', (mouse('left', 'release', 1, 2)))
    screen:try_resize(200, 8)
    -- Neovim resizes the terminal when it redraws. Wait until the cursor stops at column 200.
    retry(nil, nil, function()
      send('\0277\027[999;999H\027[6n\0278')
      matches(';200R$', take_input())
    end)
    eq('\027[67;3;2M\027[32;3;2M', (mouse('left', 'press', 1, 2)))
  end)

  it('reports drags after the program sets button-event tracking again', function()
    open_term('\027[?1002h')
    eq('\027[M !!', (mouse('left', 'press', 0, 0)))
    eq('\027[M@!"', (mouse('left', 'drag', 1, 0)))
    send('\027[?1002h')
    eq('\027[M@!#', (mouse('left', 'drag', 2, 0)))
    eq('\027[M#!#', (mouse('left', 'release', 2, 0)))
  end)

  it('gives clicks to the editor after a full reset (RIS)', function()
    open_term('\027[?1000h\027[?1006h')
    eq({ '\027[<0;7;2M', 't' }, { mouse('left', 'press', 1, 6) })
    eq('\027[<0;7;2m', (mouse('left', 'release', 1, 6)))
    send('\027c')
    -- Another cell, so that the editor doesn't count a double click.
    eq({ '', 'nt' }, { mouse('left', 'press', 2, 3) })
  end)

  -- As in xterm and libghostty-vt, DECSTR keeps the mouse modes and RIS restores the default format.
  it('keeps the mouse modes after DECSTR and resets the format on RIS #552', function()
    open_term('\027[?1000h\027[?1006h\027[!p')
    eq({ 1000, 1006 }, set_modes())
    eq({ '\027[<0;7;2M', 't' }, { mouse('left', 'press', 1, 6) })
    eq('\027[<0;7;2m', (mouse('left', 'release', 1, 6)))
    open_term('\027[?1003h\027[?1015h\027[!p')
    eq({ 1003, 1015 }, set_modes())
    eq({ '\027[67;7;2M\027[32;7;2M', 't' }, { mouse('left', 'press', 1, 6) })
    eq('\027[35;7;2M', (mouse('left', 'release', 1, 6)))
    open_term('\027[?1000h\027[?1006h\027c\027[?1000h')
    eq({ 1000 }, set_modes())
    eq({ '\027[M \'"', 't' }, { mouse('left', 'press', 1, 6) })
  end)

  describe('in alternate scroll mode (1007)', function()
    --- The DECRPM reply for mode 1007.
    local function mode_1007()
      send('\027[?1007$p')
      return take_input()
    end

    it('is off until the program sets it #549', function()
      open_term('')
      eq('\027[?1007;2$y', mode_1007())
      send('\027[?1007h')
      eq('\027[?1007;1$y', mode_1007())
      send('\027[?1007l')
      eq('\027[?1007;2$y', mode_1007())
      send('\027[?1049h')
      eq({ '', 'nt' }, { mouse('wheel', 'up', 1, 1) })
    end)

    it('sends a cursor key for each line the wheel scrolls on the alternate screen #549', function()
      open_term('\027[?1049h\027[?1007h')
      eq({ ('\027[A'):rep(3), 't' }, { mouse('wheel', 'up', 1, 1) })
      eq({ ('\027[B'):rep(3), 't' }, { mouse('wheel', 'down', 4, 100) })
      -- Shift and Ctrl scroll the height of the window, 7 lines.
      eq({ ('\027[A'):rep(7), 't' }, { mouse('wheel', 'up', 1, 1, 'S') })
      eq({ ('\027[B'):rep(7), 't' }, { mouse('wheel', 'down', 1, 1, 'C') })
      command('set mousescroll=ver:1')
      eq({ '\027[A', 't' }, { mouse('wheel', 'up', 1, 1) })
      command('set mousescroll=ver:0')
      eq({ '', 't' }, { mouse('wheel', 'up', 1, 1) })
      -- Application cursor keys (DECCKM).
      command('set mousescroll=ver:2')
      send('\027[?1h')
      eq({ ('\027OA'):rep(2), 't' }, { mouse('wheel', 'up', 1, 1) })
      eq({ ('\027OB'):rep(2), 't' }, { mouse('wheel', 'down', 1, 1) })
      -- The horizontal wheel is given to the editor as before.
      eq({ '', 'nt' }, { mouse('wheel', 'left', 1, 1) })
    end)

    it('leaves the wheel to the editor on the primary screen #549', function()
      open_term('\027[?1007h')
      eq({ '', 'nt' }, { mouse('wheel', 'up', 1, 1) })
      feed('i')
      poke_eventloop()
      send('\027[?1049h\027[?1049l')
      eq({ '', 'nt' }, { mouse('wheel', 'down', 1, 1) })
    end)

    it('reports the wheel as a mouse event while mouse tracking is on #549', function()
      open_term('\027[?1049h\027[?1007h\027[?1000h\027[?1006h')
      eq({ '\027[<64;2;2M', 't' }, { mouse('wheel', 'up', 1, 1) })
      send('\027[?1000l')
      eq({ ('\027[A'):rep(3), 't' }, { mouse('wheel', 'up', 1, 1) })
    end)

    it('does not send keys for the wheel over another window #549', function()
      open_term('\027[?1049h\027[?1007h')
      feed([[<C-\><C-N>]])
      command('new | call setline(1, range(1, 20)) | wincmd j')
      feed('i')
      poke_eventloop()
      local other = fn.win_getid(1)
      eq({ '', 't' }, { mouse('wheel', 'down', 0, 0) })
      eq(4, fn.getwininfo(other)[1].topline)
    end)

    it('is kept by DECSTR and turned off by RIS #549', function()
      open_term('\027[?1049h\027[?1007h\027[!p')
      eq('\027[?1007;1$y', mode_1007())
      eq({ ('\027[A'):rep(3), 't' }, { mouse('wheel', 'up', 1, 1) })
      send('\027c')
      eq('\027[?1007;2$y', mode_1007())
      send('\027[?1049h')
      eq({ '', 'nt' }, { mouse('wheel', 'up', 1, 1) })
    end)
  end)

  -- A window smaller than the terminal shows only part of it. The program gets the cell that the
  -- window draws under the mouse, through the window's scroll. A position that shows no cell of
  -- the terminal's screen, on a history line or past a 132-column terminal, is outside the
  -- terminal, as the number column is, so the editor handles the click (#655).
  it('reports the cell under the mouse in a window that shows part of the terminal #655', function()
    local sgr = '\027[?1000h\027[?1006h'
    -- A 40-column window without 'wrap', scrolled sideways to the cursor in column 100 of a
    -- terminal as wide as the other window.
    open_term(sgr)
    send(('0123456789'):rep(10) .. '\027[1;100H')
    feed([[<C-\><C-N>]])
    command('vsplit | vertical resize 40 | setlocal nowrap')
    feed('i')
    poke_eventloop()
    -- The refresh that gives the terminal the other window's width scrolls this window to the
    -- cursor again, so the scroll is read once the terminal has that width (#1051).
    wait_term_size(chan, api.nvim_win_get_height(0), api.nvim_win_get_width(fn.win_getid(2)))
    local leftcol = fn.winsaveview().leftcol
    eq(true, leftcol > 0)
    eq({ ('\027[<0;%d;1M'):format(leftcol + 6), 't' }, { mouse('left', 'press', 0, 5) })
    eq({ ('\027[<0;%d;1m'):format(leftcol + 6), 't' }, { mouse('left', 'release', 0, 5) })

    -- On a 3-row terminal, a 2-row window that shows its last 2 rows, and a 3-row window scrolled
    -- up to the last history line and the first 2 rows.
    open_term(sgr)
    feed([[<C-\><C-N>]])
    command('split | resize 2')
    wait_term_size(chan, 3, api.nvim_win_get_width(0))
    send('\027[999;1H\027[6n')
    eq('\027[3;1R', take_input())
    local lines = {}
    for i = 1, 9 do
      lines[i] = 'r' .. i
    end
    send('\027[H' .. table.concat(lines, '\r\n'))
    retry(nil, nil, function()
      eq(lines, api.nvim_buf_get_lines(0, 0, -1, false))
    end)
    command('wincmd j | call winrestview({"topline": 6, "lnum": 7}) | wincmd k')
    feed('i')
    poke_eventloop()
    eq(6, fn.getwininfo(fn.win_getid(2))[1].topline)
    eq({ '\027[<0;1;2M', 't' }, { mouse('left', 'press', 0, 0) })
    eq({ '\027[<0;1;2m', 't' }, { mouse('left', 'release', 0, 0) })
    eq({ '\027[<0;1;1M', 't' }, { mouse('left', 'press', 4, 0) })
    eq({ '\027[<0;1;1m', 't' }, { mouse('left', 'release', 4, 0) })
    eq({ '', 'nt' }, { mouse('left', 'press', 3, 0) })

    -- A 250-column window on a 132-column terminal.
    open_term(sgr .. '\027[?40h\027[?3h')
    eq({ '\027[<0;101;1M', 't' }, { mouse('left', 'press', 0, 100) })
    eq({ '\027[<0;101;1m', 't' }, { mouse('left', 'release', 0, 100) })
    eq({ '', 'nt' }, { mouse('left', 'press', 0, 200) })
  end)

  -- A window narrower than the terminal wraps its lines, and its top row can start in the middle
  -- of a line. The program gets the cell that the row draws under the mouse, counted from the
  -- start of the line. A position past the terminal's last column is outside it (#943).
  it('reports the cell under the mouse on wrapped rows #943', function()
    local sgr = '\027[?1000h\027[?1006h'
    open_term(sgr, 50)
    feed([[<C-\><C-N>]])
    command('vsplit | vertical resize 20')
    wait_term_size(chan, 6, 29)
    local lines = {}
    for i = 1, 5 do
      lines[i] = ('row%d:abcdefghijklmnopqrstuvwx'):format(i)
    end
    send(table.concat(lines, '\r\n') .. '\r\n$ ')
    retry(nil, nil, function()
      eq('$ ', api.nvim_buf_get_lines(0, -2, -1, true)[1])
    end)
    -- Terminal mode shows the prompt on the last row, so the top row shows line 3 from cell 20.
    feed('i')
    poke_eventloop()
    local v = fn.winsaveview()
    eq({ 3, 20 }, { v.topline, v.skipcol })
    eq({ '\027[<0;21;3M', 't' }, { mouse('left', 'press', 0, 0) })
    eq({ '\027[<0;21;3m', 't' }, { mouse('left', 'release', 0, 0) })
    local function click(row, col)
      local press, mode = mouse('left', 'press', row, col)
      mouse('left', 'release', row, col)
      return press, mode
    end
    eq({ '\027[<0;22;3M', 't' }, { click(0, 1) })
    -- Past the end of the line's text, in the terminal's last column.
    eq({ '\027[<0;29;3M', 't' }, { click(0, 8) })
    eq({ '\027[<0;1;4M', 't' }, { click(1, 0) })
    eq({ '\027[<0;25;4M', 't' }, { click(2, 4) })
    eq({ '\027[<0;4;6M', 't' }, { click(5, 3) })
    -- The other window shows whole lines.
    eq({ '\027[<0;5;1M', 't' }, { click(0, 25) })
    eq({ '', 'nt' }, { click(0, 9) })
  end)

  -- A line that the program printed over several rows is one buffer line, which a window as wide
  -- as the terminal wraps where the program's rows end, so a click on a later row reports that
  -- row's cell (#971).
  it('reports the cell under the mouse on the rows of a printed line #971', function()
    local sgr = '\027[?1000h\027[?1006h'
    open_term(sgr, 20)
    local text = ('\229\173\151'):rep(10) .. ('b'):rep(20) .. 'cc'
    send(text)
    retry(nil, nil, function()
      eq(text, api.nvim_buf_get_lines(0, 0, 1, true)[1])
    end)
    local function click(row, col)
      local press, mode = mouse('left', 'press', row, col)
      mouse('left', 'release', row, col)
      return press, mode
    end
    eq({ '\027[<0;3;1M', 't' }, { click(0, 2) })
    eq({ '\027[<0;6;2M', 't' }, { click(1, 5) })
    eq({ '\027[<0;2;3M', 't' }, { click(2, 1) })

    -- On a 3-row terminal, once the line's first row goes into history, a 3-row window that shows
    -- the whole line reports its other rows as the screen's first two rows, and its first row is
    -- outside the terminal.
    open_term(sgr, 20)
    feed([[<C-\><C-N>]])
    command('split | resize 2')
    wait_term_size(chan, 3, 20)
    send(text .. '\r\nz')
    retry(nil, nil, function()
      eq({ text, 'z' }, api.nvim_buf_get_lines(0, 0, -1, true))
    end)
    command('wincmd j | call winrestview({"topline": 1, "lnum": 1}) | wincmd k')
    feed('i')
    poke_eventloop()
    eq({ '\027[<0;6;1M', 't' }, { click(4, 5) })
    eq({ '\027[<0;2;2M', 't' }, { click(5, 1) })
    eq({ '', 'nt' }, { click(3, 2) })
  end)

  -- Until the next refresh, the window draws the screen's rows as the buffer had them at the last
  -- one, so a click reports the position that the window draws under the mouse, not the row where
  -- the program has since moved that text (#940).
  it('reports the cell that the window draws while output waits for a refresh #940', function()
    open_term('\027[?1000h\027[?1006h')
    send('\027[999;1H\027[6n')
    local height = tonumber(take_input():match('^\027%[(%d+);1R$'))
    local lines = {}
    for i = 1, height do
      lines[i] = 'r' .. i
    end
    send('\027[H' .. table.concat(lines, '\r\n'))
    retry(nil, nil, function()
      eq(lines, api.nvim_buf_get_lines(0, 0, -1, false))
    end)
    -- A synchronized update holds the refresh while two more lines scroll r1 and r2 into history.
    send('\027[?2026h\r\nx1\r\nx2')
    eq(lines, api.nvim_buf_get_lines(0, 0, -1, false))
    eq(1, fn.line('w0'))
    -- The window's first row draws r1, in the screen's first row as of the last refresh.
    eq({ '\027[<0;2;1M', 't' }, { mouse('left', 'press', 0, 1) })
    eq({ '\027[<0;2;1m', 't' }, { mouse('left', 'release', 0, 1) })
    eq({ '\027[<0;1;3M', 't' }, { mouse('left', 'press', 2, 0) })
    eq({ '\027[<0;1;3m', 't' }, { mouse('left', 'release', 2, 0) })
    -- After the update, the window draws r3 in its first row, in the screen's first row.
    send('\027[?2026l')
    retry(nil, nil, function()
      eq('x2', api.nvim_buf_get_lines(0, -2, -1, true)[1])
      eq(3, fn.line('w0'))
    end)
    eq({ '\027[<0;1;1M', 't' }, { mouse('left', 'press', 0, 0) })
    eq({ '\027[<0;1;1m', 't' }, { mouse('left', 'release', 0, 0) })
  end)

  -- A click goes to the character under it, and a click on inline virtual text to the character
  -- after the text, as in a buffer. The program gets that character's cell (#923).
  it('reports the cell of the character under the mouse after inline virtual text #923', function()
    open_term('\027[?1000h\027[?1006h')
    -- U+5B57 takes cells 1 and 2, and cells 5 and 6 are erased.
    local text = 'a\229\173\151bc  d'
    send('a\229\173\151bc\027[2Cd')
    retry(nil, nil, function()
      eq({ text }, api.nvim_buf_get_lines(0, 0, 1, true))
    end)
    local ns = api.nvim_create_namespace('test')
    for _, mark in ipairs({ { 0, 'XXXX' }, { 1, 'YY' } }) do
      api.nvim_buf_set_extmark(0, ns, 0, mark[1], {
        virt_text = { { mark[2] } },
        virt_text_pos = 'inline',
      })
    end
    screen:expect({ any = 'YY字bc  d' })
    -- The window shows XXXX in columns 0-3, a in 4, YY in 5-6, U+5B57 in 7-8, b in 9, c in 10,
    -- the erased cells in 11-12 and d in 13.
    for _, click in ipairs({
      { 4, 1 }, -- a
      { 0, 1 }, -- XXXX, before a
      { 5, 2 }, -- YY, before U+5B57
      { 8, 3 }, -- the second cell of U+5B57
      { 10, 5 }, -- c
      { 12, 7 }, -- the second erased cell
      { 13, 8 }, -- d
      { 16, 11 }, -- two cells past the text
    }) do
      eq(
        { ('\027[<0;%d;1M'):format(click[2]), 't' },
        { mouse('left', 'press', 0, click[1]) },
        'column ' .. click[1]
      )
      eq({ ('\027[<0;%d;1m'):format(click[2]), 't' }, { mouse('left', 'release', 0, click[1]) })
    end

    -- On a line that the user changed, a click also gives the cell of the character under it,
    -- counting the cells of the line's own text as the terminal does (#924).
    api.nvim_buf_clear_namespace(0, ns, 0, -1)
    api.nvim_set_option_value('modifiable', true, { buf = 0 })
    api.nvim_buf_set_lines(0, 0, 1, true, { 'x\239\191\191b' })
    api.nvim_buf_set_extmark(0, ns, 0, 0, { virt_text = { { 'XXXX' } }, virt_text_pos = 'inline' })
    screen:expect({ any = 'XXXXx{%d+:%?}b' })
    -- The window shows XXXX in columns 0-3, x in 4, U+FFFF as a mark in 5 and b in 6.
    for _, click in ipairs({
      { 4, 1 }, -- x
      { 0, 1 }, -- XXXX, before x
      { 5, 2 }, -- U+FFFF
      { 6, 3 }, -- b
      { 8, 5 }, -- two cells past the text
    }) do
      eq(
        { ('\027[<0;%d;1M'):format(click[2]), 't' },
        { mouse('left', 'press', 0, click[1]) },
        'column ' .. click[1]
      )
      eq({ ('\027[<0;%d;1m'):format(click[2]), 't' }, { mouse('left', 'release', 0, click[1]) })
    end

    -- A row keeps the cells that the program's characters took when it wrote them: U+03B1 took one
    -- cell, so b is in cell 1, though the window then draws U+03B1 in two columns.
    open_term('\027[?1000h\027[?1006h')
    send('\206\177b')
    retry(nil, nil, function()
      eq({ '\206\177b' }, api.nvim_buf_get_lines(0, 0, 1, true))
    end)
    fn.setcellwidths({ { 0x3b1, 0x3b1, 2 } })
    eq(3, fn.strdisplaywidth('\206\177b'))
    eq({ '\027[<0;2;1M', 't' }, { mouse('left', 'press', 0, 2) })
    eq({ '\027[<0;2;1m', 't' }, { mouse('left', 'release', 0, 2) })

    -- A row whose text overflows the line buffer stops after 272 characters of 30 bytes that take
    -- two cells each, in cell 544 (#904). Past the text, a click counts the cells from the end of
    -- the text, as the cursor does, not from the next character in the row.
    open_term('\027[?1000h\027[?1006h', 600)
    wait_term_size(chan, 7, 600)
    local cluster = '\229\173\151' .. ('\226\131\144'):rep(9)
    send(cluster:rep(300))
    retry(nil, 5000, function()
      eq({ cluster:rep(272) }, api.nvim_buf_get_lines(0, 0, 1, true))
    end)
    eq({ '\027[<0;546;1M', 't' }, { mouse('left', 'press', 0, 545) })
    eq({ '\027[<0;546;1m', 't' }, { mouse('left', 'release', 0, 545) })

    -- Past a row whose text fills a 132-column terminal, a click is outside the terminal.
    open_term('\027[?1000h\027[?1006h\027[?40h\027[?3h')
    send(('x'):rep(132))
    retry(nil, nil, function()
      eq({ ('x'):rep(132) }, api.nvim_buf_get_lines(0, 0, 1, true))
    end)
    eq({ '\027[<0;132;1M', 't' }, { mouse('left', 'press', 0, 131) })
    eq({ '\027[<0;132;1m', 't' }, { mouse('left', 'release', 0, 131) })
    eq({ '', 'nt' }, { mouse('left', 'press', 0, 140) })
  end)
end)

describe('terminal reset', function()
  local chan --- @type integer

  local function open_term()
    clear()
    chan = exec_lua(function()
      _G.input_data = ''
      return vim.api.nvim_open_term(0, {
        on_input = function(_, _, _, data)
          _G.input_data = _G.input_data .. data
        end,
      })
    end)
  end

  local function take_input()
    return exec_lua(function()
      local data = _G.input_data
      _G.input_data = ''
      return data
    end)
  end

  local function send(data)
    api.nvim_chan_send(chan, data)
    poke_eventloop()
  end

  local function input(keys)
    feed(keys)
    return take_input()
  end

  -- xterm and libghostty-vt keep these modes on a soft reset (DECSTR) and restore their defaults
  -- on a full reset (RIS).
  it('keeps modes on DECSTR and resets them on RIS #552', function()
    for _, modes in ipairs({
      { 9 },
      { 1000, 1004, 1006, 1047, 2004, 2026, 2031 },
      { 1002, 1005 },
      { 1003, 1015 },
      { 1049 },
      { 47 },
      { 1048 },
    }) do
      for _, reset in ipairs({ { '\027[!p', 1 }, { '\027c', 2 } }) do
        open_term()
        local set, query, want = '', '', ''
        for _, mode in ipairs(modes) do
          set = set .. ('\027[?%dh'):format(mode)
          query = query .. ('\027[?%d$p'):format(mode)
          want = want .. ('\027[?%d;%d$y'):format(mode, reset[2])
        end
        send(set .. reset[1])
        take_input()
        send(query)
        eq(want, take_input(), vim.inspect(set .. reset[1]))
      end
    end
  end)

  -- A program can't lock the keyboard (KAM) or turn on local echo (SRM), and DECRQM says so;
  -- Neovim stores both settings and reports them. 1049, like 1047, reports whether the
  -- alternate screen is active; Neovim reports each mode only after it was set (#553).
  it('answers DECRQM for ANSI modes and 1049 #553', function()
    for _, case in ipairs({
      { '', '\027[4$p\027[20$p\027[1$p\027[3$p', '\027[4;2$y\027[20;2$y\027[1;4$y\027[3;0$y' },
      { '\027[4h\027[20h', '\027[4$p\027[20$p', '\027[4;1$y\027[20;1$y' },
      { '\027[2h\027[12l', '\027[2$p\027[12$p', '\027[2;4$y\027[12;3$y' },
      { '\027[?1049h', '\027[?1049$p\027[?1047$p', '\027[?1049;1$y\027[?1047;1$y' },
      { '\027[?1049h\027[?1049l', '\027[?1049$p', '\027[?1049;2$y' },
      { '\027[?1047h', '\027[?1049$p', '\027[?1049;1$y' },
      -- DECRQM asks about the first parameter's mode (#749); a query without a mode gets no reply.
      { '', '\027[4;20$p\027[$p', '\027[4;2$y' },
    }) do
      open_term()
      send(case[1])
      take_input()
      send(case[2])
      eq(case[3], take_input(), vim.inspect(case[1] .. case[2]))
    end

    open_term()
    send('\027[2h\027[12l')
    feed('i')
    eq('ab', input('ab'))
    eq({ '' }, api.nvim_buf_get_lines(0, 0, 1, false))
  end)

  -- 1048 reports whether it was set last, as in libghostty-vt; DECSC and 1049, which also save the
  -- cursor, don't set it.
  it('answers DECRQM for 1048 #643', function()
    for _, case in ipairs({
      { '', 2 },
      { '\027[?1048h', 1 },
      { '\027[?1048h\027[?1048l', 2 },
      { '\0277', 2 },
      { '\027[?1049h', 2 },
      { '\027[?1048h\027[?1049h', 1 },
    }) do
      open_term()
      send(case[1])
      take_input()
      send('\027[?1048$p')
      eq(('\027[?1048;%d$y'):format(case[2]), take_input(), vim.inspect(case[1]))
    end
  end)

  -- A program can't change smooth scrolling (4), key auto-repeat (8), erasing with the default
  -- background (117) or kitty paste events (5522), and DECRQM says so; Neovim reports 4, 8,
  -- 5522 and 9001 set after `h`, while nothing changes. DECRQM also reports win32-input-mode (9001)
  -- permanently reset, which the terminal acts on only where b:terminal_win32_input is set (#650).
  it('answers DECRQM for modes a program cannot change #647', function()
    for _, case in ipairs({ { 4, 4 }, { 8, 3 }, { 117, 4 }, { 5522, 4 }, { 9001, 4 } }) do
      local query = ('\027[?%d$p'):format(case[1])
      open_term()
      send(
        query .. ('\027[?%dh'):format(case[1]) .. query .. ('\027[?%dl'):format(case[1]) .. query
      )
      eq(('\027[?%d;%d$y'):format(case[1], case[2]):rep(3), take_input(), tostring(case[1]))
    end
  end)

  -- A grapheme cluster always takes one cell, as wide as Nvim draws it, so DECRQM reports grapheme
  -- cluster mode (2027) permanently set, and resetting it changes nothing. Neovim lets a program
  -- reset it, and libghostty-vt then counts each character of a cluster separately.
  it('answers DECRQM for grapheme cluster mode 2027 #648', function()
    open_term()
    local query = '\027[?2027$p'
    send(query .. '\027[?2027l' .. query .. '\027[?2027h' .. query .. '\027c' .. query)
    eq(('\027[?2027;3$y'):rep(4), take_input())
    -- A family emoji takes two columns after `CSI ? 2027 l`. It is written in UTF-8 bytes because
    -- PUC Lua 5.1 has no `\u{}` escape.
    local family = '\240\159\145\168\226\128\141\240\159\145\169\226\128\141\240\159\145\167'
    send('\027[?2027l\027[HA' .. family .. '\027[6n')
    eq('\027[1;4R', take_input())
  end)

  -- XTSAVE (`CSI ? Pm s`) saves the listed modes and XTRESTORE (`CSI ? Pm r`) sets or resets each
  -- to its saved value, with what DECSET or DECRST does. The mouse modes save the selected tracking
  -- mode and format, as in xterm (#548); Neovim saves each mode's own flag.
  it('saves and restores modes with XTSAVE and XTRESTORE #550', function()
    for _, case in ipairs({
      { '\027[?2004h\027[?2004s\027[?2004l\027[?2004r', 2004, 1 },
      { '\027[?7l\027[?7s\027[?7h\027[?7r', 7, 2 },
      { '\027[?25l\027[?25s\027[?25h\027[?25r', 25, 2 },
      { '\027[?1000h\027[?1000s\027[?1000l\027[?1000r', 1000, 1 },
      { '\027[?1002h\027[?1000s\027[?1000h\027[?1000r', 1002, 1 },
      -- RIS forgets what was saved, so the mode gets the value RIS gives it; DECSTR keeps it.
      { '\027[?2004h\027[?2004s\027c\027[?2004h\027[?2004r', 2004, 2 },
      { '\027[?2004h\027[?2004s\027[!p\027[?2004l\027[?2004r', 2004, 1 },
    }) do
      open_term()
      send(case[1])
      take_input()
      send(('\027[?%d$p'):format(case[2]))
      eq(('\027[?%d;%d$y'):format(case[2], case[3]), take_input(), vim.inspect(case[1]))
    end

    -- Restoring 1049 as reset leaves the alternate screen and restores the cursor it saved.
    open_term()
    send('primary\027[?1049s\027[1;4H\027[?1049halternate\027[H\027[?1049r\027[6n')
    eq('\027[1;4R', take_input())
    retry(nil, nil, function()
      eq({ 'primary' }, api.nvim_buf_get_lines(0, 0, 1, false))
    end)
  end)

  it('keeps tab stops and LNM on DECSTR, and DECRC moves home after a reset #552', function()
    for _, case in ipairs({
      -- One tab stop, at column 4.
      { '\027[3g\027[5G\027H\r\027[!p\027[H\tX', { '    X', '' } },
      { '\027[3g\027[5G\027H\r\027c\027[H\tX', { '        X', '' } },
      -- With LNM, a vertical tab also moves to the first column.
      { '\027[20h\027[!pab\vcd', { 'ab', 'cd' } },
      { '\027[20h\027cab\vcd', { 'ab', '  cd' } },
      { '\027[2;5H\0277\027[H\027[!p\0278Y', { 'Y', '' } },
      { '\027[2;5H\0277\027[H\027c\0278Y', { 'Y', '' } },
      -- DECSTR on the alternate screen keeps the primary screen's saved cursor (#557).
      { '\027[3;3H\027[?1049h\027[!p\027[?1049lX', { '', '', '  X' } },
    }) do
      open_term()
      send(case[1])
      retry(nil, nil, function()
        eq(case[2], api.nvim_buf_get_lines(0, 0, #case[2], false), vim.inspect(case[1]))
      end)
    end
  end)

  -- A double-width line holds half the columns, as on DEC's terminals and in xterm; Neovim
  -- ignores the line-size sequences. DECSTR keeps the line's size, as xterm does (#562). The
  -- buffer has the text as one line either way; the cursor shows where it wrapped.
  it('keeps double-width lines on DECSTR and clears them on RIS #562', function()
    local x50 = ('x'):rep(50)
    for _, case in ipairs({
      { '\027#6\027[!p\027[1;1H' .. x50, '\027[2;11R' },
      { '\027#6\027c\027[1;1H' .. x50, '\027[1;51R' },
    }) do
      open_term()
      send(case[1])
      retry(nil, nil, function()
        eq({ x50, '' }, api.nvim_buf_get_lines(0, 0, 2, false), vim.inspect(case[1]))
      end)
      send('\027[6n')
      eq(case[2], take_input(), vim.inspect(case[1]))
    end
  end)

  it('reports reverse video, keeps it on DECSTR and turns it off on RIS #554', function()
    for _, case in ipairs({
      { '\027[?5h', 1 },
      { '\027[?5h\027[?5l', 2 },
      { '\027[?5h\027[!p', 1 },
      { '\027[?5h\027c', 2 },
    }) do
      open_term()
      send(case[1])
      take_input()
      send('\027[?5$p')
      eq(('\027[?5;%d$y'):format(case[2]), take_input(), vim.inspect(case[1]))
    end
  end)

  -- Nero draws reverse video, as xterm does; Neovim reports the mode set but doesn't draw it.
  it('draws reverse video until RIS #554', function()
    clear()
    local screen = Screen.new(20, 4)
    chan = api.nvim_open_term(0, {})
    send('\027[?5hx')
    screen:expect([[
      {2:^x                   }|
      {2:                    }|*2
                          |
    ]])
    send('\027cy')
    screen:expect([[
      ^y                   |
                          |*3
    ]])
  end)

  it('keeps focus reports, bracketed paste and LNM on DECSTR, but not on RIS #552', function()
    open_term()
    send('\027[?1004h\027[?2004h\027[20h\027[!p')
    eq('\027[I', input('i'))
    -- Return sends CR LF while LNM is on (#543).
    eq('\r\n', input('<CR>'))
    api.nvim_paste('x', false, -1)
    eq('\027[200~x\027[201~', take_input())
    send('\027c')
    eq('\r', input('<CR>'))
    api.nvim_paste('x', false, -1)
    eq('x', take_input())
    eq('', input([[<C-\><C-N>]]))
  end)

  it('shows output after RIS during synchronized output #552', function()
    open_term()
    send('before\r\n\027[?2026hduring\r\n\027cafter')
    retry(nil, nil, function()
      eq({ 'after' }, api.nvim_buf_get_lines(0, 0, 1, false))
    end)
  end)

  it('stops theme update reports on RIS #552', function()
    open_term()
    send('\027[?2031h\027[!p')
    command('set background=dark')
    poke_eventloop()
    eq('\027[?997;1n', take_input())
    send('\027c')
    command('set background=light')
    poke_eventloop()
    eq('', take_input())
  end)

  -- RIS leaves the alternate screen, so that later output scrolls into the history.
  it('returns to the primary screen on RIS #552', function()
    open_term()
    send('primary\r\n\027[?1049halt\r\n\027c')
    for i = 1, 30 do
      send(('line%d\r\n'):format(i))
    end
    retry(nil, nil, function()
      eq(31, api.nvim_buf_line_count(0))
      eq({ 'line1', 'line2' }, api.nvim_buf_get_lines(0, 0, 2, false))
    end)
  end)
end)

-- Reverse video (DECSCNM) is a setting of the whole display, which Nero draws (#554): every line
-- of the buffer, in history too, is drawn in the current setting, as the screen is, also the rows
-- that a resize brings back from history or re-wraps. History keeps each cell's own attributes.
-- Neovim doesn't draw reverse video.
describe('terminal reverse video in history #933', function()
  local chan --- @type integer
  local screen --- @type test.functional.ui.screen

  local function open_term(width, height)
    clear()
    screen = Screen.new(width, height)
    chan = api.nvim_open_term(0, {})
  end

  local function send(data)
    api.nvim_chan_send(chan, data)
  end

  -- Twelve lines, five of which a terminal 7 rows high moves into history.
  local lines = {}
  for i = 1, 12 do
    lines[i] = 'l' .. i
  end
  local text = table.concat(lines, '\r\n')

  local function wait_lines(n)
    retry(nil, nil, function()
      eq(n, api.nvim_buf_line_count(0))
    end)
  end

  local function click(row)
    api.nvim_input_mouse('left', 'press', '', 0, row, 0)
    api.nvim_input_mouse('left', 'release', '', 0, row, 0)
  end

  it('draws history normal once the setting is turned off', function()
    open_term(20, 8)
    send('\027[?5h' .. text)
    screen:expect([[
      {2:^l1                  }|
      {2:l2                  }|
      {2:l3                  }|
      {2:l4                  }|
      {2:l5                  }|
      {2:l6                  }|
      {2:l7                  }|
                          |
    ]])
    send('\027[?5l')
    local top = [[
      ^l1                  |
      l2                  |
      l3                  |
      l4                  |
      l5                  |
      l6                  |
      l7                  |
                          |
    ]]
    screen:expect(top)
    feed('G')
    screen:expect([[
      l6                  |
      l7                  |
      l8                  |
      l9                  |
      l10                 |
      l11                 |
      ^l12                 |
                          |
    ]])
    feed('gg')
    screen:expect(top)
    click(2)
    screen:expect([[
      l1                  |
      l2                  |
      ^l3                  |
      l4                  |
      l5                  |
      l6                  |
      l7                  |
                          |
    ]])
  end)

  it('draws history reversed once the setting is turned on', function()
    open_term(20, 8)
    send(text)
    screen:expect([[
      ^l1                  |
      l2                  |
      l3                  |
      l4                  |
      l5                  |
      l6                  |
      l7                  |
                          |
    ]])
    send('\027[?5h')
    local top = [[
      {2:^l1                  }|
      {2:l2                  }|
      {2:l3                  }|
      {2:l4                  }|
      {2:l5                  }|
      {2:l6                  }|
      {2:l7                  }|
                          |
    ]]
    screen:expect(top)
    feed('G')
    screen:expect([[
      {2:l6                  }|
      {2:l7                  }|
      {2:l8                  }|
      {2:l9                  }|
      {2:l10                 }|
      {2:l11                 }|
      {2:^l12                 }|
                          |
    ]])
    feed('gg')
    screen:expect(top)
    click(2)
    screen:expect([[
      {2:l1                  }|
      {2:l2                  }|
      {2:^l3                  }|
      {2:l4                  }|
      {2:l5                  }|
      {2:l6                  }|
      {2:l7                  }|
                          |
    ]])
  end)

  it('draws the rows that a resize brings back from history in the current setting', function()
    open_term(20, 8)
    send('\027[?5h' .. text .. '\027[?5l')
    wait_lines(12)
    screen:try_resize(20, 14)
    screen:expect([[
      ^l1                  |
      l2                  |
      l3                  |
      l4                  |
      l5                  |
      l6                  |
      l7                  |
      l8                  |
      l9                  |
      l10                 |
      l11                 |
      l12                 |
                          |*2
    ]])

    open_term(20, 8)
    send(text .. '\027[?5h')
    wait_lines(12)
    screen:try_resize(20, 14)
    screen:expect([[
      {2:^l1                  }|
      {2:l2                  }|
      {2:l3                  }|
      {2:l4                  }|
      {2:l5                  }|
      {2:l6                  }|
      {2:l7                  }|
      {2:l8                  }|
      {2:l9                  }|
      {2:l10                 }|
      {2:l11                 }|
      {2:l12                 }|
      {2:                    }|
                          |
    ]])
  end)

  it('draws a line that a resize re-wraps in the current setting', function()
    -- The first row of the a's goes into history; widening the terminal joins it to the rest.
    open_term(20, 5)
    send('\027[?5h' .. ('a'):rep(30) .. '\r\nb1\r\nb2\r\nb3\027[?5l')
    wait_lines(4)
    screen:try_resize(40, 5)
    screen:expect([[
      ^aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa          |
      b1                                      |
      b2                                      |
      b3                                      |
                                              |
    ]])
  end)

  it('draws the rows of history that a resize clears in the current setting', function()
    -- A resize clears the rows of a prompt that the shell redraws (#691), here its first row,
    -- which is in history.
    open_term(30, 7)
    local prompt = '\027]133;A;redraw=1\027\\p1\r\np2\r\np3\r\np4\r\np5\r\np6\r\np7$ '
    send('\027[?5hout1\r\nout2\r\n' .. prompt .. '\027]133;B\027\\')
    screen:expect([[
      {2:^out1                          }|
      {2:out2                          }|
      {2:p1                            }|
      {2:p2                            }|
      {2:p3                            }|
      {2:p4                            }|
                                    |
    ]])
    screen:try_resize(20, 7)
    screen:expect([[
      {2:^out1                }|
      {2:out2                }|
      {2:                    }|*4
                          |
    ]])
  end)
end)

-- Not in Neovim, which never folds a terminal buffer: folds work as in any buffer, also on the
-- lines that the program can still rewrite, and only the window of Terminal mode shows its lines
-- unfolded.
describe('terminal folds #934', function()
  local chan --- @type integer
  local screen --- @type test.functional.ui.screen

  local function open_term(width, height, settings)
    clear()
    if settings then
      command(settings)
    end
    screen = Screen.new(width, height)
    chan = open_term_with_input()
  end

  local function send(data)
    api.nvim_chan_send(chan, data)
  end

  local function numbered(first, last, name)
    local lines = {}
    for i = first, last do
      lines[#lines + 1] = (name or 'line') .. i
    end
    return table.concat(lines, '\r\n')
  end

  local function wait_line(lnum, text)
    retry(nil, nil, function()
      eq(text, api.nvim_buf_get_lines(0, lnum - 1, lnum, false)[1])
    end)
  end

  it('keep their history lines through output, resizes and the history limit', function()
    open_term(30, 11)
    send(numbered(1, 30))
    wait_line(30, 'line30')
    command('3,8fold')
    local top = [[
      ^line1                         |
      line2                         |
      {13:+--  6 lines: line3···········}|
      line9                         |
      line10                        |
      line11                        |
      line12                        |
      line13                        |
      line14                        |
      line15                        |
                                    |
    ]]
    screen:expect(top)
    send('\r\n' .. numbered(31, 40))
    wait_line(40, 'line40')
    screen:expect({ grid = top, unchanged = true })
    -- Fewer rows move lines from the screen into history, and more rows move them back.
    screen:try_resize(30, 6)
    screen:expect([[
      ^line1                         |
      line2                         |
      {13:+--  6 lines: line3···········}|
      line9                         |
      line10                        |
                                    |
    ]])
    screen:try_resize(30, 11)
    screen:expect(top)
    -- 'scrollback' drops the oldest lines, and with them the folded lines.
    command('set scrollback=25')
    send('\r\nline41')
    wait_line(35, 'line41')
    screen:expect([[
      {13:^+--  2 lines: line7···········}|
      line9                         |
      line10                        |
      line11                        |
      line12                        |
      line13                        |
      line14                        |
      line15                        |
      line16                        |
      line17                        |
                                    |
    ]])
    command('set scrollback=10')
    send('\r\nline42')
    wait_line(20, 'line42')
    screen:expect([[
      ^line23                        |
      line24                        |
      line25                        |
      line26                        |
      line27                        |
      line28                        |
      line29                        |
      line30                        |
      line31                        |
      line32                        |
                                    |
    ]])
    eq(0, fn.foldlevel(1))
  end)

  it('stay on the screen lines that the program rewrites', function()
    open_term(30, 11)
    send(numbered(1, 30))
    wait_line(30, 'line30')
    command('25,28fold')
    command('normal! G')
    screen:expect([[
      line18                        |
      line19                        |
      line20                        |
      line21                        |
      line22                        |
      line23                        |
      line24                        |
      {13:+--  4 lines: line25··········}|
      line29                        |
      ^line30                        |
                                    |
    ]])
    -- A progress bar rewrites the first folded line.
    send('\027[5;1H\027[2K50%')
    screen:expect([[
      line18                        |
      line19                        |
      line20                        |
      line21                        |
      line22                        |
      line23                        |
      line24                        |
      {13:+--  4 lines: 50%·············}|
      line29                        |
      ^line30                        |
                                    |
    ]])
    -- A full-screen program shows its own lines there, and leaving it brings the old ones back.
    send('\027[?1049h\027[H\027[2J' .. numbered(1, 9, 'full'))
    screen:expect([[
      line18                        |
      line19                        |
      line20                        |
      full1                         |
      full2                         |
      full3                         |
      full4                         |
      {13:+--  4 lines: full5···········}|
      full9                         |
      ^                              |
                                    |
    ]])
    send('\027[?1049l')
    screen:expect([[
      line18                        |
      line19                        |
      line20                        |
      line21                        |
      line22                        |
      line23                        |
      line24                        |
      {13:+--  4 lines: 50%·············}|
      line29                        |
      ^line30                        |
                                    |
    ]])
    -- Fewer rows move some of the folded lines into history.
    screen:try_resize(30, 6)
    screen:expect([[
      line23                        |
      line24                        |
      {13:+--  4 lines: 50%·············}|
      line29                        |
      ^line30                        |
                                    |
    ]])
  end)

  it('of an expression fold each command with its output as it streams', function()
    open_term(30, 8, [[set foldmethod=expr foldexpr=getline(v:lnum)=~'^\\$\ '?'>1':'=']])
    send('$ make\r\nout1\r\nout2\r\nout3\r\n$ test\r\nok1\r\nok2\r\n$ ')
    wait_line(8, '$ ')
    screen:expect([[
      {13:^+--  4 lines: $ make··········}|
      {13:+--  3 lines: $ test··········}|
      $                             |
      {1:~                             }|*4
                                    |
    ]])
    send('ls\r\nf1\r\n$ ')
    wait_line(10, '$ ')
    screen:expect([[
      {13:^+--  4 lines: $ make··········}|
      {13:+--  3 lines: $ test··········}|
      {13:+--  2 lines: $ ls············}|
      $                             |
      {1:~                             }|*3
                                    |
    ]])
  end)

  it('of an indent follow the indents of the output', function()
    open_term(30, 8, 'set foldmethod=indent shiftwidth=2')
    send('build:\r\n  step1\r\n  step2')
    wait_line(3, '  step2')
    command('normal! G')
    screen:expect([[
      build:                        |
      {13:+--  2 lines: step1···········}|
                                    |*3
      ^                              |
      {1:~                             }|
                                    |
    ]])
    -- A closed fold grows with indented output, and the program's unindented rewrite of its first
    -- line takes that line out.
    send('\r\n  step3\r\ndone')
    wait_line(5, 'done')
    screen:expect([[
      build:                        |
      {13:+--  3 lines: step1···········}|
      done                          |
                                    |
      ^                              |
      {1:~                             }|*2
                                    |
    ]])
    send('\027[2;1H\027[2Kstep1!')
    screen:expect([[
      build:                        |
      step1!                        |
      {13:+--  2 lines: step2···········}|
      done                          |
                                    |
      ^                              |
      {1:~                             }|
                                    |
    ]])
  end)

  it('show the lines of the window of Terminal mode unfolded', function()
    open_term(30, 13)
    screen:add_extra_attr_ids({
      [100] = { foreground = Screen.colors.Gray100, background = Screen.colors.DarkGreen },
      [101] = {
        foreground = Screen.colors.Gray100,
        bold = true,
        background = Screen.colors.DarkGreen,
      },
    })
    command('split')
    send('\027[?1000h\027[?1006h' .. numbered(1, 4))
    wait_line(4, 'line4')
    -- Both windows fold the lines around the program's cursor.
    command('normal! 4G')
    command('2,4fold')
    command('wincmd j | normal! 4G')
    command('2,4fold')
    command(
      [[let g:rows = [] | au TermEnter,TermLeave * call add(g:rows, [winline(), foldclosed(3)])]]
    )
    local folded = [[
      line1                         |
      {13:+--  3 lines: line2···········}|
                                    |
      {1:~                             }|*2
      {100:[Scratch] [-]                 }|
      line1                         |
      {13:^+--  3 lines: line2···········}|
                                    |
      {1:~                             }|*2
      {101:[Scratch] [-]                 }|
                                    |
    ]]
    screen:expect(folded)
    feed('i')
    screen:expect([[
      line1                         |
      {13:+--  3 lines: line2···········}|
                                    |
      {1:~                             }|*2
      {100:[Scratch] [-]                 }|
      line1                         |
      line2                         |
      line3                         |
      line4^                         |
                                    |
      {101:[Scratch] [-]                 }|
      {5:-- TERMINAL --}                |
    ]])
    -- Code that runs in the other window sees its folds.
    local upper = fn.win_getid(1)
    eq(
      { 2, -1 },
      exec_lua(function(win)
        return {
          vim.api.nvim_win_call(win, function()
            return vim.fn.foldclosed(3)
          end),
          vim.fn.foldclosed(3),
        }
      end, upper)
    )
    -- A click reaches the program on the row that it shows.
    exec_lua('_G.input_data = ""')
    api.nvim_input_mouse('left', 'press', '', 0, 8, 2)
    api.nvim_input_mouse('left', 'release', '', 0, 8, 2)
    retry(nil, nil, function()
      eq('\027[<0;3;3M\027[<0;3;3m', exec_lua('return _G.input_data'))
    end)
    feed([[<C-\><C-N>]])
    screen:expect(folded)
    eq({ { 4, -1 }, { 2, 2 } }, api.nvim_get_var('rows'))
  end)
end)

-- While mode 40 allows it, `CSI ? 3 h` makes the terminal 132 columns wide whatever the width of
-- its windows, which follow the cursor sideways, and `CSI ? 3 l` returns it to that width. Both
-- erase the screen and move the cursor home, as in xterm. Neovim makes its grid 132 columns wide
-- but keeps the window's width, so the text past it is hidden, and keeps the 132 columns after RIS.
describe('terminal 132-column mode (DECCOLM)', function()
  local chan --- @type integer

  local function open_term()
    clear()
    chan = exec_lua(function()
      _G.input_data = ''
      return vim.api.nvim_open_term(0, {
        on_input = function(_, _, _, data)
          _G.input_data = _G.input_data .. data
        end,
      })
    end)
  end

  local function take_input()
    return exec_lua(function()
      local data = _G.input_data
      _G.input_data = ''
      return data
    end)
  end

  local function send(data)
    api.nvim_chan_send(chan, data)
    poke_eventloop()
  end

  --- The terminal's width: the column of the cursor moved as far right as it goes.
  local function terminal_width()
    send('\027[1;999H\027[6n')
    return tonumber(take_input():match('%[%d+;(%d+)R'))
  end

  --- The buffer's lines without trailing blanks or trailing blank lines.
  local function text()
    local lines = api.nvim_buf_get_lines(0, 0, -1, false)
    for i, line in ipairs(lines) do
      lines[i] = line:gsub('%s+$', '')
    end
    while lines[#lines] == '' do
      table.remove(lines)
    end
    return lines
  end

  local long = ('x'):rep(100)

  it('is ignored without mode 40 #644', function()
    open_term()
    local width = api.nvim_win_get_width(0)
    send('\027[?3h' .. long)
    eq(width, terminal_width())
    send('\027[?3$p\027[?40$p')
    eq('\027[?3;2$y\027[?40;2$y', take_input())
  end)

  it('gives the program 132 columns #644', function()
    open_term()
    local width = api.nvim_win_get_width(0)
    eq(true, width < 132)
    send('ABC\r\nDEF\027[?40h\027[?3h' .. long)
    retry(nil, nil, function()
      eq({ long }, text())
    end)
    eq(132, terminal_width())
    send('\027[?3$p\027[?40$p')
    eq('\027[?3;1$y\027[?40;1$y', take_input())

    send('\027[?3l' .. long .. '\r\nEND')
    retry(nil, nil, function()
      eq({ long, 'END' }, text())
    end)
    eq(width, terminal_width())
    send('\027[?3$p')
    eq('\027[?3;2$y', take_input())
  end)

  it('keeps 132 columns when the windows change and returns to their width #644', function()
    --- The width of the wider of the two windows.
    local function widest()
      return math.max(
        api.nvim_win_get_width(fn.win_getid(1)),
        api.nvim_win_get_width(fn.win_getid(2))
      )
    end
    open_term()
    command('vsplit')
    wait_term_size(chan, api.nvim_win_get_height(0), widest())
    send('\027[?40h\027[?3h')
    eq(132, terminal_width())
    command('only')
    -- The refresh that shows `W` gives the terminal the window's width, for when 132-column mode
    -- ends (#758).
    send('\027[HW')
    retry(nil, nil, function()
      eq({ 'W' }, text())
    end)
    eq(132, terminal_width())
    send('\027[?3l')
    eq(api.nvim_win_get_width(0), terminal_width())
    command('vsplit | vertical resize 30')
    eq(true, widest() < api.nvim_get_option_value('columns', {}))
    wait_term_size(chan, api.nvim_win_get_height(0), widest())
    send('\027[?3h\027[?3l')
    eq(widest(), terminal_width())
  end)

  -- The screen is erased before the resize, so history neither gains the erased rows nor loses
  -- rows to the screen.
  it('keeps history #644', function()
    open_term()
    local lines = {}
    for i = 1, 40 do
      lines[i] = 'P' .. i
    end
    send(table.concat(lines, '\r\n'))
    local height = api.nvim_win_get_height(0)
    local history = { unpack(lines, 1, 40 - height) }
    send('\027[?40h\027[?3h')
    retry(nil, nil, function()
      eq(history, text())
    end)
    send('\027[?3l')
    retry(nil, nil, function()
      eq(history, text())
    end)
  end)

  -- DECSTR keeps both modes. RIS resets them and returns to the window's width, as xterm returns to
  -- 80 columns.
  it('keeps 132 columns on DECSTR and leaves them on RIS #644', function()
    open_term()
    local width = api.nvim_win_get_width(0)
    send('\027[?40h\027[?3h\027[!p')
    eq(132, terminal_width())
    send('\027c')
    eq(width, terminal_width())
    send('\027[?3$p\027[?40$p')
    eq('\027[?3;2$y\027[?40;2$y', take_input())
  end)

  -- The program's pty follows the terminal's width. On Windows, ConPTY passes neither mode 40 nor
  -- mode 3 on to the terminal, so a program there can't switch to 132 columns.
  it("resizes the program's pty #644", function()
    skip(is_os('win'), 'ConPTY passes neither mode 40 nor mode 3 on to the terminal')
    clear()
    local screen = tt.setup_screen()
    tt.feed_data('\027[?40h\027[?3h')
    screen:expect({ any = 'rows: 6, cols: 132' })
    tt.feed_data('\027[?3l')
    screen:expect({ any = 'rows: 6, cols: 50' })
  end)
end)

describe('terminal in-band resize reports (mode 2048)', function()
  local chan --- @type integer

  before_each(function()
    clear()
    chan = exec_lua(function()
      _G.input_data = ''
      return vim.api.nvim_open_term(0, {
        on_input = function(_, _, _, data)
          _G.input_data = _G.input_data .. data
        end,
      })
    end)
  end)

  local function take_input()
    return exec_lua(function()
      local data = _G.input_data
      _G.input_data = ''
      return data
    end)
  end

  local function send(data)
    api.nvim_chan_send(chan, data)
    poke_eventloop()
  end

  --- The terminal's size: the position of the cursor moved as far as it goes.
  local function size()
    send('\027[999;999H\027[6n')
    local rows, cols = take_input():match('^\027%[(%d+);(%d+)R$')
    return tonumber(rows), tonumber(cols)
  end

  local function report(rows, cols)
    return ('\027[48;%d;%d;0;0t'):format(rows, cols)
  end

  --- Waits for the report of a resize and checks that it gives the terminal's new size.
  local function expect_resize_report()
    local data --- @type string
    retry(nil, nil, function()
      data = exec_lua('return _G.input_data')
      neq('', data)
    end)
    take_input()
    eq(report(size()), data)
  end

  local marker = 0

  --- Waits until the terminal has applied a pending resize. The terminal updates its size before
  --- its buffer, so text written now reaches the buffer after that.
  local function wait_resized()
    marker = marker + 1
    local text = 'marker' .. marker
    send('\r\n' .. text)
    retry(nil, nil, function()
      eq(true, vim.tbl_contains(api.nvim_buf_get_lines(0, 0, -1, false), text))
    end)
  end

  it('reports the size when the mode is set and after each resize #646', function()
    send('\027[?2048$p')
    eq('\027[?2048;2$y', take_input())
    local rows, cols = size()
    send('\027[?2048h')
    eq(report(rows, cols), take_input())
    send('\027[?2048$p')
    eq('\027[?2048;1$y', take_input())
    -- Setting the mode again reports again.
    send('\027[?2048h')
    eq(report(rows, cols), take_input())

    command('vsplit')
    expect_resize_report()
    neq(cols, select(2, size()))
    command('only')
    expect_resize_report()
    eq({ rows, cols }, { size() })
    command('new')
    expect_resize_report()
    neq(rows, (size()))
  end)

  it(
    'reports nothing once the mode is reset, keeps it on DECSTR and resets it on RIS #646',
    function()
      send('\027[?2048h\027[?2048l')
      take_input()
      command('vsplit')
      wait_resized()
      eq('', take_input())

      send('\027[?2048h\027[!p')
      take_input()
      send('\027[?2048$p')
      eq('\027[?2048;1$y', take_input())
      command('only')
      expect_resize_report()

      send('\027c\027[?2048$p')
      eq('\027[?2048;2$y', take_input())
      command('vsplit')
      wait_resized()
      eq('', take_input())
    end
  )

  it('reports the size after DECCOLM resizes the terminal #646', function()
    local rows, cols = size()
    send('\027[?2048h')
    take_input()
    send('\027[?40h\027[?3h')
    retry(nil, nil, function()
      eq(report(rows, 132), exec_lua('return _G.input_data'))
    end)
    take_input()
    send('\027[?3l')
    retry(nil, nil, function()
      eq(report(rows, cols), exec_lua('return _G.input_data'))
    end)
  end)
end)

describe('terminal visibility reports (mode 2033)', function()
  local visible, hidden = '\027[?999;1n', '\027[?999;2n'
  local screen --- @type test.functional.ui.screen
  local chan --- @type integer
  local term_buf --- @type integer

  --- Makes the current buffer a terminal whose program input collects in `_G.input_data`.
  local function open_term()
    chan = exec_lua(function()
      _G.input_data = ''
      return vim.api.nvim_open_term(0, {
        on_input = function(_, _, _, data)
          _G.input_data = _G.input_data .. data
        end,
      })
    end)
    term_buf = api.nvim_get_current_buf()
  end

  before_each(function()
    clear()
    screen = Screen.new(50, 7)
    open_term()
  end)

  local function take_input()
    return exec_lua(function()
      local data = _G.input_data
      _G.input_data = ''
      return data
    end)
  end

  local function send(data)
    api.nvim_chan_send(chan, data)
    poke_eventloop()
  end

  --- Waits until the events queued so far have run.
  local function wait_events()
    exec_lua(function()
      local done = false
      vim.schedule(function()
        done = true
      end)
      vim.wait(10000, function()
        return done
      end)
    end)
  end

  --- Redraws, which queues a report if the windows changed the visibility, and waits until it has
  --- been sent.
  local function sync()
    command('redraw')
    wait_events()
  end

  --- Runs `cmd` and checks that the program then gets exactly `input`.
  local function expect_after(cmd, input)
    command(cmd)
    sync()
    eq(input, take_input())
  end

  it('reports the visibility when the mode is set and when asked #645', function()
    send('\027[?2033$p')
    eq('\027[?2033;2$y', take_input())
    send('\027[?998n')
    eq(visible, take_input())
    send('\027[?2033h')
    eq(visible, take_input())
    send('\027[?2033$p')
    eq('\027[?2033;1$y', take_input())
    -- Setting the mode again reports again.
    send('\027[?2033h')
    eq(visible, take_input())
    -- Resetting the mode reports nothing, and a later change isn't reported.
    send('\027[?2033l')
    eq('', take_input())
    expect_after('enew', '')
    send('\027[?998n')
    eq(hidden, take_input())
  end)

  it('reports when windows show or hide the terminal #645', function()
    send('\027[?2033h')
    take_input()
    expect_after('enew', hidden)
    expect_after('sbuffer ' .. term_buf, visible)
    -- A second window on the terminal changes nothing, nor does closing one of the two.
    expect_after('split', '')
    expect_after('close', '')
    expect_after('close', hidden)
    expect_after('buffer ' .. term_buf, visible)
    -- A window without rows doesn't show the terminal.
    command('set winminheight=0')
    expect_after('new', '')
    expect_after('resize', hidden)
    expect_after('wincmd =', visible)
  end)

  it('reports when another tab page is shown #645', function()
    send('\027[?2033h')
    take_input()
    expect_after('tabnew', hidden)
    expect_after('sbuffer ' .. term_buf, visible)
    expect_after('close', hidden)
    expect_after('tabprevious', visible)
  end)

  it('reports when the only floating window on the terminal is hidden #645', function()
    send('\027[?2033h')
    take_input()
    local win = api.nvim_open_win(
      term_buf,
      false,
      { relative = 'editor', row = 1, col = 1, width = 20, height = 2 }
    )
    expect_after('enew', '')
    api.nvim_win_set_config(win, { hide = true })
    sync()
    eq(hidden, take_input())
    api.nvim_win_set_config(win, { hide = false })
    sync()
    eq(visible, take_input())
    api.nvim_win_close(win, true)
    sync()
    eq(hidden, take_input())
  end)

  it('reports when a UI attaches or detaches #645', function()
    send('\027[?2033h')
    take_input()
    -- Without a redraw: no UI may redraw after the last one detaches.
    screen:detach()
    wait_events()
    eq(hidden, take_input())
    screen:attach()
    wait_events()
    eq(visible, take_input())

    -- A terminal opened while no UI is attached is not visible.
    clear()
    open_term()
    send('\027[?2033h')
    eq(hidden, take_input())
    screen = Screen.new(50, 7)
    wait_events()
    eq(visible, take_input())
  end)

  it('knows whether a new terminal may be visible before a redraw #645', function()
    --- Opens a terminal on a new buffer, shown in the current window if `shown`, and sets the mode
    --- before Nvim redraws.
    local function open(shown)
      return exec_lua(function(shown_)
        local buf = vim.api.nvim_create_buf(false, true)
        if shown_ then
          vim.api.nvim_set_current_buf(buf)
        end
        local data = ''
        local new_chan = vim.api.nvim_open_term(buf, {
          on_input = function(_, _, _, d)
            data = data .. d
          end,
        })
        vim.api.nvim_chan_send(new_chan, '\027[?2033h')
        return data
      end, shown)
    end
    eq(visible, open(true))
    eq(hidden, open(false))
  end)

  it('keeps the mode on DECSTR and resets it on RIS, which keeps the visibility #645', function()
    send('\027[?2033h\027[!p')
    take_input()
    send('\027[?2033$p')
    eq('\027[?2033;1$y', take_input())
    expect_after('enew', hidden)
    send('\027c')
    send('\027[?2033$p')
    eq('\027[?2033;2$y', take_input())
    send('\027[?998n')
    eq(hidden, take_input())
    expect_after('buffer ' .. term_buf, '')
    send('\027[?998n')
    eq(visible, take_input())
  end)
end)

describe('terminal input', function()
  it('sends various special keys with modifiers', function()
    clear()
    local screen = tt.setup_child_nvim({
      '-u',
      'NONE',
      '-i',
      'NONE',
      '--cmd',
      'colorscheme vim',
      '--cmd',
      'set notermguicolors',
      '-c',
      'while 1 | redraw | echo keytrans(getcharstr(-1, #{simplify: 0})) | endwhile',
    })
    screen:expect([[
      ^                                                  |
      {100:~}                                                 |*3
      {3:[No Name]                       0,0-1          All}|
                                                        |
      {5:-- TERMINAL --}                                    |
    ]])
    local keys = {
      '<Tab>',
      '<CR>',
      '<Esc>',
      '<M-Tab>',
      '<M-CR>',
      '<M-Esc>',
      '<BS>',
      '<S-Tab>',
      '<Insert>',
      '<S-Insert>',
      '<Del>',
      '<S-Del>',
      '<PageUp>',
      '<PageDown>',
      '<S-Up>',
      '<C-Up>',
      '<Up>',
      '<S-Down>',
      '<C-Down>',
      '<Down>',
      '<S-Left>',
      '<C-Left>',
      '<Left>',
      '<S-Right>',
      '<C-Right>',
      '<Right>',
      '<S-Home>',
      '<C-Home>',
      '<Home>',
      '<S-End>',
      '<C-End>',
      '<End>',
      '<C-LeftMouse><0,0>',
      '<C-LeftDrag><0,1>',
      '<C-LeftRelease><0,1>',
      '<LeftMouse><0,1>',
      '<LeftRelease><0,1>',
      '<2-LeftMouse><0,1>',
      '<2-LeftDrag><0,0>',
      '<2-LeftRelease><0,0>',
      '<M-MiddleMouse><0,0>',
      '<M-MiddleDrag><0,1>',
      '<M-MiddleRelease><0,1>',
      '<MiddleMouse><0,1>',
      '<MiddleRelease><0,1>',
      '<2-MiddleMouse><0,1>',
      '<2-MiddleDrag><0,0>',
      '<2-MiddleRelease><0,0>',
      '<S-RightMouse><0,0>',
      '<S-RightDrag><0,1>',
      '<S-RightRelease><0,1>',
      '<RightMouse><0,1>',
      '<RightRelease><0,1>',
      '<2-RightMouse><0,1>',
      '<2-RightDrag><0,0>',
      '<2-RightRelease><0,0>',
      '<S-X1Mouse><0,0>',
      '<S-X1Drag><0,1>',
      '<S-X1Release><0,1>',
      '<X1Mouse><0,1>',
      '<X1Release><0,1>',
      '<2-X1Mouse><0,1>',
      '<2-X1Drag><0,0>',
      '<2-X1Release><0,0>',
      '<S-X2Mouse><0,0>',
      '<S-X2Drag><0,1>',
      '<S-X2Release><0,1>',
      '<X2Mouse><0,1>',
      '<X2Release><0,1>',
      '<2-X2Mouse><0,1>',
      '<2-X2Drag><0,0>',
      '<2-X2Release><0,0>',
      '<S-ScrollWheelUp>',
      '<S-ScrollWheelDown>',
      '<ScrollWheelUp>',
      '<ScrollWheelDown>',
      '<S-ScrollWheelLeft>',
      '<S-ScrollWheelRight>',
      '<ScrollWheelLeft>',
      '<ScrollWheelRight>',
    }
    -- FIXME: The escape sequence to enable kitty keyboard mode doesn't work on Windows
    if not is_os('win') then
      table.insert(keys, '<S-BS>')
      table.insert(keys, '<C-I>')
      table.insert(keys, '<C-M>')
      table.insert(keys, '<C-[>')
    end
    for _, key in ipairs(keys) do
      feed(key)
      screen:expect(([[
                                                          |
        {100:~}                                                 |*3
        {3:[No Name]                       0,0-1          All}|
        %s^ {MATCH: *}|
        {5:-- TERMINAL --}                                    |
      ]]):format(key:gsub('<%d+,%d+>$', '')))
    end
  end)
end)

if is_os('win') then
  describe(':terminal in Windows', function()
    local screen

    before_each(function()
      clear()
      command('set modifiable swapfile undolevels=20')
      poke_eventloop()
      local cmd = { 'cmd.exe', '/K', 'PROMPT=$g$s' }
      screen = tt.setup_screen(nil, cmd)
    end)

    it('"put" operator sends data normally', function()
      feed('<c-\\><c-n>G')
      local s = ':: tty ready'
      fn.setreg('a', s .. '\n:: appended ' .. s .. '\n\n')
      feed('"ap"ap')
      screen:expect([[
                                                        |
      > :: tty ready                                    |
      > :: appended :: tty ready                        |
      > :: tty ready                                    |
      > :: appended :: tty ready                        |
      ^>                                                 |
                                                        |
      ]])
      -- operator count is also taken into consideration
      feed('3"ap')
      screen:expect([[
      > :: appended :: tty ready                        |
      > :: tty ready                                    |
      > :: appended :: tty ready                        |
      > :: tty ready                                    |
      > :: appended :: tty ready                        |
      ^>                                                 |
                                                        |
      ]])
    end)

    it('":put" command sends data normally', function()
      feed('<c-\\><c-n>G')
      local s = ':: tty ready'
      fn.setreg('a', s .. '\n:: appended ' .. s .. '\n\n')
      feed(':put a<CR>')
      screen:expect([[
                                                        |
      > :: tty ready                                    |
      > :: appended :: tty ready                        |
      >                                                 |
                                                        |
      ^                                                  |
      :put a                                            |
      ]])
      -- line argument is only used to move the cursor
      feed(':6put a<CR>')
      screen:expect([[
                                                        |
      > :: tty ready                                    |
      > :: appended :: tty ready                        |
      > :: tty ready                                    |
      > :: appended :: tty ready                        |
      ^>                                                 |
      :6put a                                           |
      ]])
    end)
  end)
end

describe('termopen() (deprecated alias to `jobstart(…,{term=true})`)', function()
  before_each(clear)

  it('disallowed when textlocked', function()
    command("autocmd TextYankPost <buffer> ++once call termopen('foo')")
    matches(
      'Vim%(call%):E565: Not allowed to change text or change window$',
      pcall_err(command, 'normal! yy')
    )

    feed('q:')
    eq('Vim:jobstart(...,{term=true}) requires unmodified buffer', pcall_err(fn.termopen, 'bar'))
  end)
end)

describe('jobstart(…,{term=true})', function()
  before_each(clear)

  describe('$COLORTERM value', function()
    before_each(function()
      -- Outer value should never be propagated to :terminal
      fn.setenv('COLORTERM', 'wrongvalue')
    end)

    local function test_term_colorterm(expected, opts)
      local screen = Screen.new(50, 4)
      fn.jobstart({
        nvim_prog,
        '-u',
        'NONE',
        '-i',
        'NONE',
        '--headless',
        '-c',
        'echo $COLORTERM | quit',
      }, vim.tbl_extend('error', opts, { term = true }))
      screen:expect(([[
        ^%s{MATCH:%%s+}|
        [Process exited 0]                                |
                                                          |*2
      ]]):format(expected))
    end

    describe("with 'notermguicolors'", function()
      before_each(function()
        command('set notermguicolors')
      end)
      it('is empty by default', function()
        test_term_colorterm('', {})
      end)
      it('can be overridden', function()
        test_term_colorterm('expectedvalue', { env = { COLORTERM = 'expectedvalue' } })
      end)
    end)

    describe("with 'termguicolors'", function()
      before_each(function()
        command('set termguicolors')
      end)
      it('is "truecolor" by default', function()
        test_term_colorterm('truecolor', {})
      end)
      it('can be overridden', function()
        test_term_colorterm('expectedvalue', { env = { COLORTERM = 'expectedvalue' } })
      end)
    end)
  end)
end)

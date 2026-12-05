local t = require('test.testutil')
local n = require('test.functional.testnvim')()

local describe, it, before_each = t.describe, t.it, t.before_each
local clear, eval, eq = n.clear, n.eval, t.eq
local feed, command = n.feed, n.command
local exec_lua = n.exec_lua
local api = n.api

describe('ModeChanged', function()
  before_each(function()
    clear()
  end)

  it('picks up terminal mode changes', function()
    command('let g:count = 0')
    command('au ModeChanged * let g:event = copy(v:event)')
    command('au ModeChanged * let g:count += 1')

    command('term')
    feed('i')
    eq({
      old_mode = 'nt',
      new_mode = 't',
    }, eval('g:event'))
    feed('<c-\\><c-n>')
    eq({
      old_mode = 't',
      new_mode = 'nt',
    }, eval('g:event'))
    eq(3, eval('g:count'))
    command('bd!')

    -- v:event is cleared after the autocommand is done
    eq({}, eval('v:event'))
  end)

  it('does not repeatedly trigger for scheduled callback', function()
    exec_lua([[
      vim.g.s_count = 0
      vim.g.s_mode = ""
      vim.g.t_count = 0
      vim.g.t_mode = ""
      vim.api.nvim_create_autocmd("ModeChanged", {
        callback = function()
          vim.g.s_count = vim.g.s_count + 1
          vim.g.s_mode = vim.api.nvim_get_mode().mode
          vim.schedule(function()
            vim.g.t_count = vim.g.t_count + 1
            vim.g.t_mode = vim.api.nvim_get_mode().mode
          end)
        end,
      })
    ]])

    feed('d')
    eq(1, eval('g:s_count'))
    eq('no', eval('g:s_mode'))
    eq(1, eval('g:t_count'))
    eq('no', eval('g:t_mode'))

    feed('<Esc>')
    eq(2, eval('g:s_count'))
    eq('n', eval('g:s_mode'))
    eq(2, eval('g:t_count'))
    eq('n', eval('g:t_mode'))
  end)

  describe('after autocommands were blocked', function()
    local ns

    before_each(function()
      ns = api.nvim_create_namespace('nvim.multicursor')
      command('let g:log = []')
      command(
        [[au ModeChanged * call add(g:log, v:event.old_mode .. ':' .. v:event.new_mode .. (v:cascading ? '*' : ''))]]
      )
    end)

    local function setup(cursors)
      api.nvim_buf_clear_namespace(0, ns, 0, -1)
      api.nvim_buf_set_lines(0, 0, -1, true, { 'one two', 'two three', 'three four' })
      api.nvim_win_set_cursor(0, { 1, 0 })
      command('let g:log = []')
      if cursors then
        api.nvim_buf_set_extmark(0, ns, 1, 0, {})
        api.nvim_buf_set_extmark(0, ns, 2, 0, {})
      end
    end

    it('reports a multicursor Insert-mode edit once', function()
      -- Saves 'relativenumber' on entering Insert mode and restores it on leaving.
      command('au ModeChanged *:i let g:rnu = &l:rnu | setlocal nornu')
      command('au ModeChanged i:* let &l:rnu = g:rnu')
      command([[inoremap <F3> <Cmd>call add(g:log, 'mode=' .. mode(1))<CR>]])
      -- The edit is replayed at the other cursors with autocommands blocked.
      for _, case in ipairs({
        { 'ia<Esc>', { 'n:i', 'i:n' }, { 'aone two', 'atwo three', 'athree four' } },
        {
          'ia<F3>b<Esc>',
          { 'n:i', 'mode=i', 'i:n' },
          { 'abone two', 'abtwo three', 'abthree four' },
        },
        { 'cwX<Esc>', { 'n:no', 'no:i', 'i:n' }, { 'X two', 'X three', 'X four' } },
      }) do
        local keys, events, lines = case[1], case[2], case[3]
        for _, cursors in ipairs({ false, true }) do
          local msg = keys .. (cursors and ' with cursors' or '')
          setup(cursors)
          command('setlocal relativenumber')
          feed(keys)
          eq(events, eval('g:log'), msg)
          eq(true, api.nvim_get_option_value('relativenumber', {}), msg)
          if cursors then
            eq(lines, api.nvim_buf_get_lines(0, 0, -1, true), msg)
          end
        end
      end
    end)

    it('still reports the mode changes of replays that run autocommands', function()
      -- Replaying these edits at the other cursors runs autocommands, with v:cascading set.
      for _, case in ipairs({
        { '3iZ<Esc>', { 'n:i', 'i:n', 'n:i*', 'i:n*', 'n:i*', 'i:n*' } },
        { 'x', { 'n:no', 'no:n', 'n:no*', 'no:n*', 'n:no*', 'no:n*' } },
      }) do
        setup(true)
        feed(case[1])
        eq(case[2], eval('g:log'), case[1])
      end
    end)

    it('reports leaving Operator-pending mode after zq places cursors', function()
      -- zq places the cursors with autocommands blocked.
      for _, case in ipairs({
        { 'zqw', { 'n:no', 'no:n' } },
        { 'Vjzqw<Esc>', { 'n:V', 'V:n', 'n:no', 'no:n' } },
      }) do
        setup(false)
        feed(case[1])
        eq(case[2], eval('g:log'), case[1])
        eq(true, #api.nvim_buf_get_extmarks(0, ns, 0, -1, {}) > 0, case[1])
      end
    end)

    it('reports leaving the command line after a preview runs :normal', function()
      -- The preview runs with autocommands blocked, and its changes are undone.
      exec_lua(function()
        local function norm(o)
          vim.cmd('normal! ' .. o.args)
        end
        vim.api.nvim_create_user_command('Norm', norm, {
          nargs = 1,
          preview = function(o)
            vim.g.previews = vim.g.previews + 1
            norm(o)
            return 1
          end,
        })
      end)
      for _, icm in ipairs({ 'nosplit', '' }) do
        api.nvim_set_option_value('inccommand', icm, {})
        setup(false)
        command('let g:previews = 0')
        feed(':Norm Ax')
        n.poke_eventloop()
        feed('<CR>')
        eq({ 'n:c', 'c:n', 'n:i', 'i:n' }, eval('g:log'), icm)
        eq(icm ~= '', eval('g:previews') > 0, icm)
        eq('one twox', api.nvim_get_current_line(), icm)
      end
    end)
  end)
end)

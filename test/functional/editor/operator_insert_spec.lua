local t = require('test.testutil')
local n = require('test.functional.testnvim')()

local describe, it = t.describe, t.it
local eq = t.eq

describe('c, I and A', function()
  local other = { 'o1 o2 o3 o4 o5 o6 o7 o8', 'p1', 'q1', 'r1' }

  -- Runs `keys` on "a1" to "d4" while an InsertLeave autocommand runs `cmd`.
  -- The window below shows `other` with 'formatoptions' "a", so formatting
  -- would change it. Returns the lines of the edited buffer and of the
  -- current buffer, and the last error.
  local function run(keys, cmd)
    n.clear()
    return n.exec_lua(function(k, c, o)
      local buf = vim.api.nvim_get_current_buf()
      vim.bo.bufhidden = 'hide'
      vim.api.nvim_buf_set_lines(buf, 0, -1, true, { 'a1', 'b2', 'c3', 'd4' })
      vim.cmd('belowright new')
      vim.bo.formatoptions = 'a'
      vim.bo.textwidth = 20
      vim.api.nvim_buf_set_lines(0, 0, -1, true, o)
      vim.cmd('wincmd p')
      vim.cmd('autocmd InsertLeave * ++once ' .. c)
      vim.api.nvim_feedkeys(vim.keycode(k), 'xt', false)
      return {
        vim.api.nvim_buf_get_lines(buf, 0, -1, true),
        vim.api.nvim_buf_get_lines(0, 0, -1, true),
        vim.v.errmsg,
      }
    end, keys, cmd, other)
  end

  it('leave a buffer that InsertLeave makes current unchanged', function()
    for _, case in ipairs({
      { 'cwX<Esc>', { 'X', 'b2', 'c3', 'd4' } },
      { 'VjIX<Esc>', { 'Xa1', 'b2', 'c3', 'd4' } },
      { '0l<C-v>2jcX<Esc>', { 'aX', 'b', 'c', 'd4' } },
      { '<C-v>2jIX<Esc>', { 'Xa1', 'b2', 'c3', 'd4' } },
      { '<C-v>2j$AX<Esc>', { 'a1X', 'b2', 'c3', 'd4' } },
    }) do
      local keys, edited = unpack(case)
      eq({ edited, other, '' }, run(keys, 'wincmd p'), keys)
    end
  end)

  it('report no error when InsertLeave hides the edited buffer', function()
    for _, case in ipairs({
      { '0l<C-v>2jcX<Esc>', { 'aX', 'b', 'c', 'd4' } },
      { '<C-v>2jIX<Esc>', { 'Xa1', 'b2', 'c3', 'd4' } },
      { '<C-v>2j$AX<Esc>', { 'a1X', 'b2', 'c3', 'd4' } },
    }) do
      local keys, edited = unpack(case)
      eq({ edited, { 'new' }, '' }, run(keys, 'enew | call setline(1, "new")'), keys)
    end
  end)

  it('repeat Visual-block text when InsertLeave changes only the window', function()
    for _, case in ipairs({
      { '0l<C-v>2jcX<Esc>', { 'aX', 'bX', 'cX', 'd4' } },
      { '<C-v>2jIX<Esc>', { 'Xa1', 'Xb2', 'Xc3', 'd4' } },
      { '<C-v>2j$AX<Esc>', { 'a1X', 'b2X', 'c3X', 'd4' } },
    }) do
      local keys, edited = unpack(case)
      eq({ edited, edited, '' }, run(keys, 'split'), keys)
    end
  end)
end)

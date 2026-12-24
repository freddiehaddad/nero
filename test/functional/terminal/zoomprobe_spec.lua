local t = require('test.testutil')
local describe, it, before_each = t.describe, t.it, t.before_each
local n = require('test.functional.testnvim')()
local Screen = require('test.functional.ui.screen')

local feed, command, eval = n.feed, n.command, n.eval

local function ms(t0)
  return string.format('%.0f', (vim.uv.hrtime() - t0) / 1e6)
end

local function done(job)
  return n.exec_lua(function(j)
    return vim.fn.jobwait({ j }, 0)[1]
  end, job)
end

local function wait_marker()
  local t0 = vim.uv.hrtime()
  while true do
    local found = n.exec_lua(function()
      for _, l in ipairs(vim.api.nvim_buf_get_lines(0, 0, -1, false)) do
        if l:find('ZZ2END', 1, true) then
          return true
        end
      end
      return false
    end)
    if found then
      return ms(t0)
    end
    if (vim.uv.hrtime() - t0) > 60e9 then
      return 'timeout'
    end
    vim.uv.sleep(20)
  end
end

local loop = 'ifor i in $(seq 1 10000); do echo -n $i; done; echo; echo ZZ$((1+1))END\r\n'

local function finish(job, t)
  local t0 = vim.uv.hrtime()
  local r = n.exec_lua(function(j)
    vim.fn.chansend(j, 'exit\n')
    return vim.fn.jobwait({ j }, 60000)
  end, job)
  t[#t + 1] = 'exit=' .. ms(t0) .. '(' .. tostring(r[1]) .. ')'
end

local prg = os.getenv('ZPRG')
if prg and prg ~= '' then
  n.nvim_argv[1] = prg
  n.nvim_prog = prg
end

describe('zoomprobe', function()
  before_each(function()
    local rt = os.getenv('ZRT')
    if rt and rt ~= '' then
      n.clear({ env = { VIMRUNTIME = rt } })
    else
      n.clear()
    end
    io.stderr:write('\nPROBE version ' .. n.exec_lua('return tostring(vim.version())') .. '\n')
  end)
  for rep = 1, tonumber(os.getenv('ZREPS') or '3') do
    for _, sz in ipairs({ 50, 5000 }) do
      it('D slow writes at ' .. sz .. ' ' .. rep, function()
        local t, t0 = {}, vim.uv.hrtime()
        local screen = Screen.new(50, 50, { rgb = false })
        feed([[:terminal<cr>]])
        local job = eval('b:terminal_job_id')
        screen:try_resize(sz, sz)
        command('call jobresize(b:terminal_job_id, ' .. sz .. ', ' .. sz .. ')')
        t[#t + 1] = 'big=' .. ms(t0)
        feed('ifor i in $(seq 1 1000); do echo -n $i; sleep 0.001; done; echo; echo ZZ$((1+1))END\r\n')
        t[#t + 1] = 'marker=' .. wait_marker()
        screen:try_resize(50, 50)
        command('call jobresize(b:terminal_job_id, 50, 50)')
        finish(job, t)
        io.stderr:write('\nPROBE D' .. sz .. ' ' .. table.concat(t, ' ') .. ' total=' .. ms(t0) .. '\n')
      end)
    end    for _, sz in ipairs({ 50, 1000, 5000 }) do
      it('E big output at ' .. sz .. ' ' .. rep, function()
        local t, t0 = {}, vim.uv.hrtime()
        local screen = Screen.new(50, 50, { rgb = false })
        feed([[:terminal<cr>]])
        local job = eval('b:terminal_job_id')
        screen:try_resize(sz, sz)
        command('call jobresize(b:terminal_job_id, ' .. sz .. ', ' .. sz .. ')')
        t[#t + 1] = 'big=' .. ms(t0)
        feed('iseq 1 100000 | tr -d "\\n"; echo; echo ZZ$((1+1))END\r\n')
        t[#t + 1] = 'marker=' .. wait_marker()
        screen:try_resize(50, 50)
        command('call jobresize(b:terminal_job_id, 50, 50)')
        finish(job, t)
        io.stderr:write('\nPROBE E' .. sz .. ' ' .. table.concat(t, ' ') .. ' total=' .. ms(t0) .. '\n')
      end)
    end    for _, sz in ipairs({ 50, 5000 }) do
      it('F lines at ' .. sz .. ' ' .. rep, function()
        local t, t0 = {}, vim.uv.hrtime()
        local screen = Screen.new(50, 50, { rgb = false })
        feed([[:terminal<cr>]])
        local job = eval('b:terminal_job_id')
        screen:try_resize(sz, sz)
        command('call jobresize(b:terminal_job_id, ' .. sz .. ', ' .. sz .. ')')
        t[#t + 1] = 'big=' .. ms(t0)
        t[#t + 1] = 'shell=' .. n.eval('&shell')
        feed('ifor i in $(seq 1 ' .. (os.getenv('ZLINES') or '6000') .. '); do echo $i; done; echo ZZ$((1+1))END\r\n')
        t[#t + 1] = 'marker=' .. wait_marker()
        screen:try_resize(50, 50)
        command('call jobresize(b:terminal_job_id, 50, 50)')
        finish(job, t)
        io.stderr:write('\nPROBE F' .. sz .. ' ' .. table.concat(t, ' ') .. ' total=' .. ms(t0) .. '\n')
      end)
    end    for _, sz in ipairs({ 50, 5000 }) do
      it('G slow lines at ' .. sz .. ' ' .. rep, function()
        local t, t0 = {}, vim.uv.hrtime()
        local screen = Screen.new(50, 50, { rgb = false })
        feed([[:terminal<cr>]])
        local job = eval('b:terminal_job_id')
        screen:try_resize(sz, sz)
        command('call jobresize(b:terminal_job_id, ' .. sz .. ', ' .. sz .. ')')
        t[#t + 1] = 'big=' .. ms(t0)
        feed('ifor i in $(seq 1 ' .. (os.getenv('ZLINES') or '1000') .. '); do echo $i; sleep 0.001; done; echo ZZ$((1+1))END\r\n')
        t[#t + 1] = 'marker=' .. wait_marker()
        screen:try_resize(50, 50)
        command('call jobresize(b:terminal_job_id, 50, 50)')
        finish(job, t)
        io.stderr:write('\nPROBE G' .. sz .. ' ' .. table.concat(t, ' ') .. ' total=' .. ms(t0) .. '\n')
      end)
    end    it('A original order ' .. rep, function()
      local t, t0 = {}, vim.uv.hrtime()
      local screen = Screen.new(50, 50, { rgb = false })
      feed([[:terminal<cr>]])
      local job = eval('b:terminal_job_id')
      feed(loop)
      screen:try_resize(5000, 5000)
      command('call jobresize(b:terminal_job_id, 5000, 5000)')
      t[#t + 1] = 'big=' .. ms(t0)
      screen:try_resize(50, 50)
      command('call jobresize(b:terminal_job_id, 50, 50)')
      t[#t + 1] = 'small=' .. ms(t0)
      t[#t + 1] = 'marker=' .. wait_marker()
      finish(job, t)
      io.stderr:write('\nPROBE A ' .. table.concat(t, ' ') .. ' total=' .. ms(t0) .. '\n')
    end)
    it('B output at 50 cols, then resize ' .. rep, function()
      local t, t0 = {}, vim.uv.hrtime()
      local screen = Screen.new(50, 50, { rgb = false })
      feed([[:terminal<cr>]])
      local job = eval('b:terminal_job_id')
      feed(loop)
      t[#t + 1] = 'marker=' .. wait_marker()
      screen:try_resize(5000, 5000)
      command('call jobresize(b:terminal_job_id, 5000, 5000)')
      t[#t + 1] = 'big=' .. ms(t0)
      screen:try_resize(50, 50)
      command('call jobresize(b:terminal_job_id, 50, 50)')
      t[#t + 1] = 'small=' .. ms(t0)
      finish(job, t)
      io.stderr:write('\nPROBE B ' .. table.concat(t, ' ') .. ' total=' .. ms(t0) .. '\n')
    end)
    it('C output at 5000x5000, then shrink ' .. rep, function()
      local t, t0 = {}, vim.uv.hrtime()
      local screen = Screen.new(50, 50, { rgb = false })
      feed([[:terminal<cr>]])
      local job = eval('b:terminal_job_id')
      screen:try_resize(5000, 5000)
      command('call jobresize(b:terminal_job_id, 5000, 5000)')
      t[#t + 1] = 'big=' .. ms(t0)
      feed(loop)
      if os.getenv('ZSAMPLE') then
        local pid = n.fn.getpid()
        vim.uv.sleep(5000)
        os.execute(
          ('ps -axo pid,ppid,pcpu,state,etime,command | grep -E "nero|nvim|bash|seq" | grep -v grep >&2; sample %d 5 -file /tmp/zsample_%d.txt >/dev/null 2>&1'):format(pid, pid)
        )
      end
      t[#t + 1] = 'marker=' .. wait_marker()
      screen:try_resize(50, 50)
      command('call jobresize(b:terminal_job_id, 50, 50)')
      t[#t + 1] = 'small=' .. ms(t0)
      finish(job, t)
      io.stderr:write('\nPROBE C ' .. table.concat(t, ' ') .. ' total=' .. ms(t0) .. '\n')
      local _ = done
    end)
  end
end)

local t = require('test.testutil')
local n = require('test.functional.testnvim')()
local Screen = require('test.functional.ui.screen')

t.describe('terminal scrollback', function()
  local path

  t.before_each(function()
    n.clear()
    path = t.tmpname()
    local file = assert(io.open(path, 'wb'))
    for i = 1, 100000 do
      file:write(('build %06d: compiling source file\n'):format(i))
    end
    assert(file:close())
  end)

  t.after_each(function()
    os.remove(path)
  end)

  for _, limit in ipairs({ 10000, 100000 }) do
    t.it(('drains a build log with %d history rows'):format(limit), function()
      local ms = n.exec_lua(function(file, history)
        vim.o.scrollback = history
        local name = vim.fs.basename(file)
        local argv = vim.fn.has('win32') == 1 and { 'cmd.exe', '/d', '/c', 'type', name }
          or { 'cat', name }
        local status
        local start = vim.uv.hrtime()
        assert(vim.fn.jobstart(argv, {
          cwd = vim.fs.dirname(file),
          term = true,
          on_exit = function(_, rc)
            status = rc
          end,
        }) > 0)
        assert(vim.wait(90000, function()
          return status ~= nil
        end))
        local elapsed = (vim.uv.hrtime() - start) / 1e6
        assert(status == 0, 'terminal job exited with status ' .. tostring(status))
        assert(vim.fn.search('^build 100000:', 'nw') > 0)
        return elapsed
      end, path, limit)
      print(('\nterminal 100k lines (%d scrollback): %.1f ms'):format(limit, ms))
    end)
  end
end)

t.describe('terminal hyperlinks', function()
  t.before_each(n.clear)

  t.it('drains 50k lines with distinct OSC 8 hyperlinks', function()
    local ms = n.exec_lua(function()
      local lines = {}
      for i = 1, 50000 do
        lines[i] = ('\27]8;;file:///src/file%06d.c\27\\file%06d.c\27]8;;\27\\: compiled'):format(
          i,
          i
        )
      end
      local data = table.concat(lines, '\r\n') .. '\r\nDONE'
      local buf = vim.api.nvim_get_current_buf()
      local chan = vim.api.nvim_open_term(buf, {})
      local start = vim.uv.hrtime()
      for i = 1, #data, 65536 do
        vim.api.nvim_chan_send(chan, data:sub(i, i + 65535))
      end
      assert(vim.wait(90000, function()
        return vim.api.nvim_buf_get_lines(buf, -2, -1, false)[1] == 'DONE'
      end, 5))
      return (vim.uv.hrtime() - start) / 1e6
    end)
    local screen = Screen.new(50, 5)
    screen:add_extra_attr_ids({ [100] = { url = 'file:///src/file050000.c' } })
    n.command('normal! G')
    screen:expect({ any = vim.pesc('{100:file050000.c}: compiled') })
    print(('\nterminal 50k distinct hyperlinks: %.1f ms'):format(ms))
  end)
end)

t.describe('terminal output through nvim_open_term()', function()
  t.before_each(n.clear)

  for _, kind in ipairs({ 'plain', 'SGR', 'full-screen redraw' }) do
    t.it(('processes %s output'):format(kind), function()
      local r = n.exec_lua(function(name)
        local filler = ('abcdefghij'):rep(6)
        local parts = {}
        local data
        if name == 'plain' then
          for i = 1, 200000 do
            parts[i] = ('line %06d %s'):format(i, filler)
          end
          data = table.concat(parts, '\r\n')
        elseif name == 'SGR' then
          for i = 1, 100000 do
            local seg = {}
            for j = 1, 10 do
              seg[j] = ('\27[38;5;%dm\27[48;5;%dmseg%02d'):format((i + j) % 256, (i * j) % 256, j)
            end
            parts[i] = table.concat(seg) .. '\27[0m'
          end
          data = table.concat(parts, '\r\n')
        else
          parts[1] = '\27[?1049h'
          for f = 1, 3000 do
            parts[#parts + 1] = '\27[H'
            for row = 1, 22 do
              parts[#parts + 1] = ('\27[%d;1H\27[3%dm%05d %s\27[0m'):format(
                row,
                (f + row) % 8,
                f,
                filler
              )
            end
          end
          parts[#parts + 1] = '\27[?1049l'
          data = table.concat(parts)
        end
        local payload = data .. '\r\nDONE-SENTINEL'
        local chunks = {}
        for i = 1, #payload, 65536 do
          chunks[#chunks + 1] = payload:sub(i, i + 65535)
        end

        local buf = vim.api.nvim_get_current_buf()
        local chan = vim.api.nvim_open_term(buf, {})
        vim.wait(50)
        local send_ns = 0
        local start = vim.uv.hrtime()
        for _, chunk in ipairs(chunks) do
          local send_start = vim.uv.hrtime()
          vim.api.nvim_chan_send(chan, chunk)
          send_ns = send_ns + (vim.uv.hrtime() - send_start)
          vim.wait(0)
        end
        assert(vim.wait(120000, function()
          for _, line in ipairs(vim.api.nvim_buf_get_lines(buf, -30, -1, false)) do
            if vim.trim(line) == 'DONE-SENTINEL' then
              return true
            end
          end
          return false
        end, 5))
        return {
          mb = #payload / 1e6,
          ms = (vim.uv.hrtime() - start) / 1e6,
          send_ms = send_ns / 1e6,
        }
      end, kind)
      print(
        ('\nterminal %.1f MB %s output: %.1f ms (%.1f ms in nvim_chan_send)'):format(
          r.mb,
          kind,
          r.ms,
          r.send_ms
        )
      )
    end)
  end
end)

t.describe('terminal resize', function()
  t.before_each(n.clear)

  t.it('changes the width 20 times with 100k lines of history', function()
    local ms = n.exec_lua(function()
      vim.o.columns = 80
      local buf = vim.api.nvim_get_current_buf()
      local chan = vim.api.nvim_open_term(buf, {})
      vim.bo[buf].scrollback = 100000
      local lines = {}
      for i = 1, 100000 do
        lines[i] = ('line%06d'):format(i)
      end
      vim.api.nvim_chan_send(chan, table.concat(lines, '\r\n') .. '\r\n')
      assert(vim.wait(20000, function()
        return vim.api.nvim_buf_line_count(buf) > 100000
      end, 10))

      local function cpu_ms()
        local usage = vim.uv.getrusage()
        return (usage.utime.sec + usage.stime.sec) * 1e3
          + (usage.utime.usec + usage.stime.usec) / 1e3
      end
      local start = cpu_ms()
      for i = 1, 20 do
        vim.o.columns = i % 2 == 0 and 80 or 79
        vim.wait(50)
      end
      vim.wait(500)
      return cpu_ms() - start
    end)
    print(('\nterminal 20 width changes with 100k history lines: %.1f ms CPU'):format(ms))
  end)

  for _, cells in ipairs({ 2000, 10000, 100000 }) do
    t.it(('changes the width 20 times with a %d-cell line across history'):format(cells), function()
      local ms = n.exec_lua(function(cells_)
        vim.o.columns = 80
        local buf = vim.api.nvim_get_current_buf()
        local reply
        local chan = vim.api.nvim_open_term(buf, {
          on_input = function(_, _, _, data)
            reply = data
          end,
        })
        vim.bo[buf].scrollback = 100000
        local lines = {}
        for i = 1, 100000 do
          lines[i] = ('line%06d'):format(i)
        end
        -- The long line has no line break, so its last rows stay on the screen. The terminal
        -- answers the position request after it has processed the line.
        vim.api.nvim_chan_send(
          chan,
          table.concat(lines, '\r\n') .. '\r\n' .. ('x'):rep(cells_) .. '\27[6n'
        )
        assert(vim.wait(20000, function()
          return reply ~= nil
        end, 10))
        vim.wait(100)

        local function cpu_ms()
          local usage = vim.uv.getrusage()
          return (usage.utime.sec + usage.stime.sec) * 1e3
            + (usage.utime.usec + usage.stime.usec) / 1e3
        end
        local start = cpu_ms()
        for i = 1, 20 do
          vim.o.columns = i % 2 == 0 and 80 or 79
          vim.wait(50)
        end
        vim.wait(500)
        return cpu_ms() - start
      end, cells)
      print(
        ('\nterminal 20 width changes with a %d-cell line across history: %.1f ms CPU'):format(
          cells,
          ms
        )
      )
    end)
  end

  -- A taller window takes lines back from history. After the width changes, they come back from
  -- rows of the old width.
  t.it('changes the height 100 times with 100k wrapped lines of history', function()
    local ms = n.exec_lua(function()
      vim.o.lines = 60
      vim.o.columns = 80
      local buf = vim.api.nvim_get_current_buf()
      local reply
      local chan = vim.api.nvim_open_term(buf, {
        on_input = function(_, _, _, data)
          reply = data
        end,
      })
      vim.bo[buf].scrollback = 100000
      -- Each line takes three rows at 80 columns.
      local lines = {}
      for i = 1, 100000 do
        lines[i] = ('line%06d'):format(i) .. ('x'):rep(190)
      end
      vim.api.nvim_chan_send(chan, table.concat(lines, '\r\n') .. '\r\n\27[6n')
      assert(vim.wait(20000, function()
        return reply ~= nil
      end, 10))
      vim.o.columns = 79
      vim.wait(500)

      local function cpu_ms()
        local usage = vim.uv.getrusage()
        return (usage.utime.sec + usage.stime.sec) * 1e3
          + (usage.utime.usec + usage.stime.usec) / 1e3
      end
      local start = cpu_ms()
      for i = 1, 100 do
        vim.cmd.resize(i % 2 == 0 and 5 or 50)
        vim.wait(50)
      end
      vim.wait(500)
      return cpu_ms() - start
    end)
    print(('\nterminal 100 height changes with 100k wrapped history lines: %.1f ms CPU'):format(ms))
  end)
end)

t.describe('terminal history memory', function()
  t.before_each(n.clear)

  t.it('keeps 100k lines of 70 characters', function()
    local r = n.exec_lua(function()
      vim.o.columns = 80
      local filler = ('x'):rep(63)
      local parts = {}
      for i = 1, 100000 do
        parts[i] = ('%06d %s'):format(i, filler)
      end
      local payload = table.concat(parts, '\r\n') .. '\r\nEND'
      local chunks = {}
      for i = 1, #payload, 65536 do
        chunks[#chunks + 1] = payload:sub(i, i + 65535)
      end
      parts, payload = nil, nil
      collectgarbage()
      collectgarbage()

      local base = vim.uv.resident_set_memory()
      local buf = vim.api.nvim_get_current_buf()
      local chan = vim.api.nvim_open_term(buf, {})
      vim.bo[buf].scrollback = 100000
      for _, chunk in ipairs(chunks) do
        vim.api.nvim_chan_send(chan, chunk)
        vim.wait(0)
      end
      assert(vim.wait(60000, function()
        for _, line in ipairs(vim.api.nvim_buf_get_lines(buf, -30, -1, false)) do
          if vim.trim(line) == 'END' then
            return true
          end
        end
        return false
      end, 10))
      collectgarbage()
      collectgarbage()
      return {
        mib = (vim.uv.resident_set_memory() - base) / 1048576,
        lines = vim.api.nvim_buf_line_count(buf),
      }
    end)
    t.eq(100001, r.lines)
    print(('\nterminal history of 100k 70-character lines: %.1f MiB RSS growth'):format(r.mib))
  end)

  -- A line longer than the terminal is one line of history, so the default 'scrollback' keeps
  -- 10000 whole lines (#971). The output is made as it is sent, so the baseline holds no copy.
  for _, case in ipairs({ { 1000, 12000 }, { 10000, 11000 } }) do
    local len, count = case[1], case[2]
    t.it(('keeps %d lines of %d characters'):format(count, len), function()
      local r = n.exec_lua(function(l, m)
        vim.o.columns = 80
        local filler = ('x'):rep(l - 7)
        collectgarbage()
        collectgarbage()
        local base = vim.uv.resident_set_memory()
        local start = vim.uv.hrtime()
        local buf = vim.api.nvim_get_current_buf()
        local chan = vim.api.nvim_open_term(buf, {})
        local pending, size = {}, 0
        local function flush()
          vim.api.nvim_chan_send(chan, table.concat(pending))
          pending, size = {}, 0
          vim.wait(0)
        end
        for i = 1, m do
          local line = ('%06d %s\r\n'):format(i, filler)
          pending[#pending + 1] = line
          size = size + #line
          if size >= 65536 then
            flush()
          end
        end
        pending[#pending + 1] = 'END'
        flush()
        assert(vim.wait(600000, function()
          for _, line in ipairs(vim.api.nvim_buf_get_lines(buf, -30, -1, false)) do
            if vim.trim(line) == 'END' then
              return true
            end
          end
          return false
        end, 10))
        local ms = (vim.uv.hrtime() - start) / 1e6
        collectgarbage()
        collectgarbage()
        local mib = (vim.uv.resident_set_memory() - base) / 1048576
        local kept = 0
        for _, line in ipairs(vim.api.nvim_buf_get_lines(buf, 0, -1, true)) do
          kept = kept + #line
        end
        return { mib = mib, kept = kept, ms = ms }
      end, len, count)
      print(
        ('\nterminal history of %d %d-character lines: %.1f MiB RSS growth, %.1f M characters kept'):format(
          count,
          len,
          r.mib,
          r.kept / 1e6
        )
      )
      print(('terminal history of %d %d-character lines time: %.0f ms'):format(count, len, r.ms))
    end)
  end
end)

t.describe('terminal drawing', function()
  t.before_each(n.clear)

  -- Every line of a 160x50 window, with a color change every 10 cells: what each redraw of a
  -- terminal window costs to look up the program's attributes.
  for _, kind in ipairs({ 'ASCII', 'CJK' }) do
    t.it(('redraws a window of colored %s lines'):format(kind), function()
      Screen.new(160, 51)
      local ms = n.exec_lua(function(name)
        local text = name == 'ASCII' and 'abcdefghij'
          or '\229\173\151\229\173\151\229\173\151\229\173\151\229\173\151'
        local rows = {}
        for row = 1, 50 do
          local seg = {}
          for j = 1, 16 do
            seg[j] = ('\27[38;5;%dm\27[48;5;%dm%s'):format((row + j) % 256, (row * j) % 256, text)
          end
          rows[row] = table.concat(seg) .. '\27[0m'
        end
        local buf = vim.api.nvim_get_current_buf()
        local chan = vim.api.nvim_open_term(buf, {})
        vim.api.nvim_chan_send(chan, table.concat(rows, '\r\n') .. '\r\nDONE')
        assert(vim.wait(10000, function()
          return vim.api.nvim_buf_get_lines(buf, -2, -1, false)[1] == 'DONE'
        end))
        vim.cmd('normal! gg')
        vim.cmd('redraw!')
        local start = vim.uv.hrtime()
        for _ = 1, 100 do
          vim.cmd('redraw!')
        end
        return (vim.uv.hrtime() - start) / 1e6
      end, kind)
      print(('\nterminal redraw of 160x50 colored %s lines, 100 times: %.1f ms'):format(kind, ms))
    end)
  end
end)

t.describe('terminal windows', function()
  t.before_each(n.clear)

  -- 100k lines of 72 characters into an 80-column terminal in Terminal mode, drawn after each
  -- chunk: in one window, and in a 40-column window, where each line takes two rows and the top
  -- line can show only its end, beside an 80-column window that follows the output.
  for _, case in ipairs({ 'one window', 'a window narrower than the terminal' }) do
    t.it(('draws output in Terminal mode in %s'):format(case), function()
      local narrow = case ~= 'one window'
      Screen.new(narrow and 121 or 80, 25)
      local chan = n.api.nvim_open_term(0, {})
      if narrow then
        n.command('vsplit | vertical resize 40')
      end
      n.feed('i')
      n.poke_eventloop()
      t.eq('t', n.api.nvim_get_mode().mode)
      local ms = n.exec_lua(function(chan)
        local filler = ('abcdefghij'):rep(6)
        local parts = {}
        for i = 1, 100000 do
          parts[i] = ('line %06d %s'):format(i, filler)
        end
        local payload = table.concat(parts, '\r\n') .. '\r\nDONE'
        local buf = vim.api.nvim_get_current_buf()
        vim.wait(50)
        local start = vim.uv.hrtime()
        for i = 1, #payload, 65536 do
          vim.api.nvim_chan_send(chan, payload:sub(i, i + 65535))
          vim.wait(0)
          vim.cmd.redraw()
        end
        assert(vim.wait(60000, function()
          return vim.api.nvim_buf_get_lines(buf, -2, -1, false)[1] == 'DONE'
        end, 5))
        vim.cmd.redraw()
        return (vim.uv.hrtime() - start) / 1e6
      end, chan)
      t.eq('t', n.api.nvim_get_mode().mode)
      print(('\nterminal 7.4 MB output in Terminal mode in %s: %.1f ms'):format(case, ms))
    end)
  end
end)

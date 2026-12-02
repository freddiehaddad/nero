local t = require('test.testutil')
local n = require('test.functional.testnvim')()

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

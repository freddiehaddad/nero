local t = require('test.testutil')
local n = require('test.functional.testnvim')()
local Screen = require('test.functional.ui.screen')

local describe, it = t.describe, t.it

--- Whether `screen` shows `needle` on any row, whatever its highlighting.
local function shows(screen, needle)
  return function()
    for _, row in ipairs(screen._grids[1].rows) do
      local cells = {}
      for _, cell in ipairs(row) do
        cells[#cells + 1] = cell.text
      end
      if table.concat(cells):find(needle, 1, true) then
        return
      end
    end
    error(('screen does not show %q'):format(needle))
  end
end

describe('keyword completion perf', function()
  for _, count in ipairs({ 1000, 16000 }) do
    it(('shows %d generated candidates'):format(3 * count), function()
      local samples = {}
      for round = 0, 5 do
        n.clear({
          args_rm = { '--cmd' },
          args = { '--clean', '--cmd', n.runtime_set },
        })
        local screen = Screen.new(100, 30)
        n.exec_lua(function(size)
          local lines = {}
          for i = 0, size - 1 do
            lines[#lines + 1] = ('component_%05d compute_%05d comparable_%05d'):format(i, i, i)
          end
          lines[#lines + 1] = 'comp'
          vim.api.nvim_buf_set_lines(0, 0, -1, true, lines)
        end, count)
        n.command('set complete=.,b completeopt=menu,menuone,noselect')
        t.eq(0, n.eval('&verbose'))
        n.feed('G$a')
        screen:expect({ mode = 'insert' })

        local start = vim.uv.hrtime()
        n.feed('<C-n>')
        screen:expect({ condition = shows(screen, 'component_00000'), mode = 'insert' })
        local elapsed = (vim.uv.hrtime() - start) / 1e6
        n.exec_lua(function(size)
          local info = vim.fn.complete_info({ 'items', 'selected' })
          assert(#info.items == 3 * size)
          assert(info.selected == -1)
          for i = 0, size - 1 do
            for j, prefix in ipairs({ 'component', 'compute', 'comparable' }) do
              assert(info.items[3 * i + j].word == ('%s_%05d'):format(prefix, i))
            end
          end
        end, count)
        n.feed('<C-e><Esc>')
        screen:expect({ mode = 'normal' })
        t.eq('comp', n.api.nvim_get_current_line())
        if round > 0 then
          samples[#samples + 1] = elapsed
        end
      end
      table.sort(samples)
      print(
        ('\nkeyword completion %d candidates input-to-UI: %.3f ms median'):format(
          3 * count,
          samples[3]
        )
      )
    end)
  end
end)

local t = require('test.testutil')
local n = require('test.functional.testnvim')()
local Screen = require('test.functional.ui.screen')

local describe, it, before_each = t.describe, t.it, t.before_each
local clear, api = n.clear, n.api
local exec_lua = n.exec_lua
local eq = t.eq
local eq_partial = t.eq_partial
local command = n.command

describe('ui/cursor', function()
  local screen

  before_each(function()
    clear()
    screen = Screen.new(25, 5)
  end)

  it("'guicursor' is published as a UI event", function()
    local function cursor_mode(overrides)
      return vim.tbl_extend('force', {
        blinkoff = 0,
        blinkon = 0,
        blinkwait = 0,
        cell_percentage = 0,
        cursor_shape = 'block',
        hl_id = 0,
        id_lm = 0,
        attr = {},
        attr_lm = {},
      }, overrides)
    end

    local expected_mode_info = {
      [1] = cursor_mode({ name = 'normal', mouse_shape = 0, short_name = 'n' }),
      [2] = cursor_mode({ name = 'visual', mouse_shape = 0, short_name = 'v' }),
      [3] = cursor_mode({
        cell_percentage = 25,
        cursor_shape = 'vertical',
        name = 'insert',
        mouse_shape = 0,
        short_name = 'i',
      }),
      [4] = cursor_mode({
        cell_percentage = 20,
        cursor_shape = 'horizontal',
        name = 'replace',
        mouse_shape = 0,
        short_name = 'r',
      }),
      [5] = cursor_mode({ name = 'cmdline_normal', mouse_shape = 0, short_name = 'c' }),
      [6] = cursor_mode({
        cell_percentage = 25,
        cursor_shape = 'vertical',
        name = 'cmdline_insert',
        mouse_shape = 0,
        short_name = 'ci',
      }),
      [7] = cursor_mode({
        cell_percentage = 20,
        cursor_shape = 'horizontal',
        name = 'cmdline_replace',
        mouse_shape = 0,
        short_name = 'cr',
      }),
      [8] = cursor_mode({
        cell_percentage = 20,
        cursor_shape = 'horizontal',
        name = 'operator',
        mouse_shape = 0,
        short_name = 'o',
      }),
      [9] = cursor_mode({
        cell_percentage = 25,
        cursor_shape = 'vertical',
        name = 'visual_select',
        mouse_shape = 0,
        short_name = 've',
      }),
      [10] = { name = 'cmdline_hover', mouse_shape = 0, short_name = 'e' },
      [11] = { name = 'statusline_hover', mouse_shape = 0, short_name = 's' },
      [12] = { name = 'statusline_drag', mouse_shape = 0, short_name = 'sd' },
      [13] = { name = 'vsep_hover', mouse_shape = 0, short_name = 'vs' },
      [14] = { name = 'vsep_drag', mouse_shape = 0, short_name = 'vd' },
      [15] = { name = 'more', mouse_shape = 0, short_name = 'm' },
      [16] = { name = 'more_lastline', mouse_shape = 0, short_name = 'ml' },
      [17] = cursor_mode({ name = 'showmatch', short_name = 'sm' }),
      [18] = cursor_mode({
        blinkoff = 500,
        blinkon = 500,
        name = 'terminal',
        hl_id = 3,
        id_lm = 3,
        attr = { reverse = true },
        attr_lm = { reverse = true },
        short_name = 't',
      }),
    }

    screen:expect(function()
      -- Default 'guicursor', published on startup.
      eq(expected_mode_info, screen._mode_info)
      eq(true, screen._cursor_style_enabled)
      eq('normal', screen.mode)
    end)

    -- Event is published ONLY if the cursor style changed.
    screen._mode_info = nil
    command("echo 'test'")
    screen:expect {
      grid = [[
      ^                         |
      {1:~                        }|*3
      test                     |
    ]],
      condition = function()
        eq(nil, screen._mode_info)
      end,
    }

    -- Change the cursor style.
    n.command('hi Cursor guibg=DarkGray')
    n.command(
      'set guicursor=n-v-c:block,i-ci-ve:ver25,r-cr-o:hor20'
        .. ',a:blinkwait700-blinkoff400-blinkon250-Cursor/lCursor'
        .. ',sm:block-blinkwait175-blinkoff150-blinkon175'
    )

    -- Update the expected values.
    for _, m in ipairs(expected_mode_info) do
      if m.name == 'showmatch' then
        if m.blinkon then
          m.blinkon = 175
        end
        if m.blinkoff then
          m.blinkoff = 150
        end
        if m.blinkwait then
          m.blinkwait = 175
        end
      else
        if m.blinkon then
          m.blinkon = 250
        end
        if m.blinkoff then
          m.blinkoff = 400
        end
        if m.blinkwait then
          m.blinkwait = 700
        end
      end
      if m.hl_id then
        m.hl_id = 67
        m.attr = { background = Screen.colors.DarkGray }
      end
      if m.id_lm then
        m.id_lm = 82
        m.attr_lm = {}
      end
    end

    -- Assert the new expectation.
    screen:expect(function()
      for i, v in ipairs(expected_mode_info) do
        eq(v, screen._mode_info[i])
      end
      eq(true, screen._cursor_style_enabled)
      eq('normal', screen.mode)
    end)

    -- Change hl groups only, should update the styles
    n.command('hi Cursor guibg=Red')
    n.command('hi lCursor guibg=Green')

    -- Update the expected values.
    for _, m in ipairs(expected_mode_info) do
      if m.hl_id then
        m.attr = { background = Screen.colors.Red }
      end
      if m.id_lm then
        m.attr_lm = { background = Screen.colors.Green }
      end
    end
    -- Assert the new expectation.
    screen:expect(function()
      eq(expected_mode_info, screen._mode_info)
      eq(true, screen._cursor_style_enabled)
      eq('normal', screen.mode)
    end)

    -- update the highlight again to hide cursor
    n.command('hi Cursor blend=100')

    for _, m in ipairs(expected_mode_info) do
      if m.hl_id then
        m.attr = { background = Screen.colors.Red, blend = 100 }
      end
    end
    screen:expect {
      grid = [[
      ^                         |
      {1:~                        }|*3
      test                     |
    ]],
      condition = function()
        eq(expected_mode_info, screen._mode_info)
      end,
    }

    -- Another cursor style.
    api.nvim_set_option_value(
      'guicursor',
      'n-v-c:ver35-blinkwait171-blinkoff172-blinkon173'
        .. ',ve:hor35,o:ver50,i-ci:block,r-cr:hor90,sm:ver42',
      {}
    )
    screen:expect(function()
      local named = {}
      for _, m in ipairs(screen._mode_info) do
        named[m.name] = m
      end
      eq_partial({
        normal = { cursor_shape = 'vertical', cell_percentage = 35 },
        visual_select = { cursor_shape = 'horizontal', cell_percentage = 35 },
        operator = { cursor_shape = 'vertical', cell_percentage = 50 },
        insert = { cursor_shape = 'block' },
        showmatch = { cursor_shape = 'vertical', cell_percentage = 42 },
        cmdline_replace = { cell_percentage = 90 },
      }, named)
      eq_partial({ blinkwait = 171, blinkoff = 172, blinkon = 173 }, named.normal)
    end)

    -- If there is no setting for guicursor, it becomes the default setting.
    api.nvim_set_option_value(
      'guicursor',
      'n:ver35-blinkwait171-blinkoff172-blinkon173-Cursor/lCursor',
      {}
    )
    screen:expect(function()
      for _, m in ipairs(screen._mode_info) do
        if m.name ~= 'normal' then
          eq('block', m.cursor_shape or 'block')
          eq(0, m.blinkon or 0)
          eq(0, m.blinkoff or 0)
          eq(0, m.blinkwait or 0)
          eq(0, m.hl_id or 0)
          eq(0, m.id_lm or 0)
        end
      end
    end)
  end)

  it("empty 'guicursor' sets cursor_shape=block in all modes", function()
    api.nvim_set_option_value('guicursor', '', {})
    screen:expect(function()
      -- Empty 'guicursor' sets enabled=false.
      eq(false, screen._cursor_style_enabled)
      for _, m in ipairs(screen._mode_info) do
        if m['cursor_shape'] ~= nil then
          eq_partial({ cursor_shape = 'block', blinkon = 0, hl_id = 0, id_lm = 0 }, m)
        end
      end
    end)
  end)

  it("'set all&' reapplies 'guicursor'", function()
    command('set guicursor=n:ver25')
    screen:expect(function()
      eq('vertical', screen._mode_info[1].cursor_shape)
      eq(25, screen._mode_info[1].cell_percentage)
    end)

    command('set all&')
    screen:expect(function()
      eq_partial({ cursor_shape = 'block', blinkon = 0, blinkoff = 0 }, screen._mode_info[1])
      eq(true, screen._cursor_style_enabled)
    end)
  end)

  -- The cursor's colors are those of its groups in the highlight namespace that nvim_set_hl_ns()
  -- selects, and change when it selects another one, when a group in it changes, and when a group
  -- that a cursor group leads to through links changes. A window's namespace doesn't change them:
  -- UIs get one cursor style for all windows. Neovim master keeps the colors of the last change to
  -- a cursor group itself, looked up in the namespace that was active then (#1008).
  it('has the colors of the selected highlight namespace #1008', function()
    command('set guicursor=n:block-Cursor/lCursor')
    command('highlight Cursor guibg=#303030')
    command('highlight lCursor guibg=#313131')
    local ns = api.nvim_create_namespace('cursor')
    api.nvim_set_hl(ns, 'Cursor', { bg = '#a3a3a3' })
    --- Expects the background colors of the Normal-mode cursor's two groups.
    local function expect(bg, bg_lm, unchanged)
      screen:expect({
        condition = function()
          local m = screen._mode_info[1]
          eq('normal', m.name)
          eq({ bg, bg_lm }, { m.attr.background, m.attr_lm.background })
        end,
        unchanged = unchanged,
      })
    end
    expect(0x303030, 0x313131)
    api.nvim_set_hl_ns(ns)
    expect(0xa3a3a3, 0x313131)
    command('highlight Cursor guibg=#404040')
    expect(0xa3a3a3, 0x313131, true)
    api.nvim_set_hl(ns, 'Cursor', { bg = '#c3c3c3' })
    expect(0xc3c3c3, 0x313131)
    api.nvim_set_hl(ns, 'lCursor', { bg = '#c4c4c4' })
    expect(0xc3c3c3, 0xc4c4c4)
    api.nvim_set_hl_ns(0)
    expect(0x404040, 0x313131)

    -- A link of a cursor group, and a change to the linked group.
    command('highlight Foo guibg=#111111')
    command('highlight! link Cursor Foo')
    expect(0x111111, 0x313131)
    command('highlight Foo guibg=#222222')
    expect(0x222222, 0x313131)

    -- The namespace's links, to its own groups and to global ones, whose colors can be Normal's.
    api.nvim_set_hl(ns, 'Cursor', { link = 'Baz' })
    api.nvim_set_hl(ns, 'Baz', { bg = '#888888' })
    api.nvim_set_hl(ns, 'lCursor', { link = 'Bar' })
    command('highlight Bar guibg=#555555')
    api.nvim_set_hl_ns(ns)
    expect(0x888888, 0x555555)
    api.nvim_set_hl(ns, 'Baz', { bg = '#999999' })
    expect(0x999999, 0x555555)
    command('highlight Bar guibg=#666666')
    expect(0x999999, 0x666666)
    command('highlight Bar guibg=fg')
    command('highlight Normal guifg=#777777')
    expect(0x999999, 0x777777)

    -- A decoration provider for the namespace keeps the highlights it has, and computes the ones it
    -- lacks; Neovim master drops them (#1010).
    exec_lua(function()
      vim.api.nvim_set_decoration_provider(ns, {
        _on_hl_def = function(_, _, name)
          return name == 'Bar' and { bg = '#aaaaaa', fallback = false } or nil
        end,
      })
    end)
    expect(0x999999, 0xaaaaaa)
    api.nvim_set_hl_ns(0)
    expect(0x222222, 0x313131)

    -- A window's namespace doesn't change them.
    local ns2 = api.nvim_create_namespace('window')
    api.nvim_set_hl(ns2, 'Cursor', { bg = '#a4a4a4' })
    api.nvim_win_set_hl_ns(0, ns2)
    command('highlight Foo guibg=#121212')
    expect(0x121212, 0x313131)
  end)

  it(':sleep does not hide cursor when sleeping', function()
    n.feed(':sleep 300m | echo 42')
    screen:expect([[
                               |
      {1:~                        }|*3
      :sleep 300m | echo 42^    |
    ]])
    n.feed('\n')
    screen:expect({
      grid = [[
      ^                         |
      {1:~                        }|*3
      :sleep 300m | echo 42    |
    ]],
      timeout = 100,
    })
    screen:expect([[
      ^                         |
      {1:~                        }|*3
      42                       |
    ]])
  end)

  it(':sleep! hides cursor when sleeping', function()
    n.feed(':sleep! 300m | echo 42')
    screen:expect([[
                               |
      {1:~                        }|*3
      :sleep! 300m | echo 42^   |
    ]])
    n.feed('\n')
    screen:expect({
      grid = [[
                               |
      {1:~                        }|*3
      :sleep! 300m | echo 42   |
    ]],
      timeout = 100,
    })
    screen:expect([[
      ^                         |
      {1:~                        }|*3
      42                       |
    ]])
  end)
end)

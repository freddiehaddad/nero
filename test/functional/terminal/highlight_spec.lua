local t = require('test.testutil')
local n = require('test.functional.testnvim')()
local Screen = require('test.functional.ui.screen')
local tt = require('test.functional.testterm')

local describe, it, before_each = t.describe, t.it, t.before_each
local assert_alive = n.assert_alive
local feed, clear = n.feed, n.clear
local api = n.api
local testprg, command = n.testprg, n.command
local fn, eval = n.fn, n.eval
local exec_lua = n.exec_lua
local nvim_set = n.nvim_set
local is_os, eq = t.is_os, t.eq
local skip = t.skip
local retry = t.retry

describe(':terminal highlight', function()
  local screen

  before_each(function()
    clear()
    screen = Screen.new(50, 7, { rgb = false })
    screen:set_default_attr_ids({
      [1] = { foreground = 45 },
      [2] = { background = 46 },
      [3] = { foreground = 45, background = 46 },
      [4] = { bold = true, italic = true, underline = true, strikethrough = true },
      [5] = { bold = true },
      [6] = { foreground = 12 },
      [7] = { bold = true, reverse = true },
      [8] = { background = 11 },
      [9] = { foreground = 130 },
      [10] = { reverse = true },
      [11] = { background = 11 },
      [12] = { bold = true, underdouble = true },
      [13] = { italic = true, undercurl = true },
      [14] = { underdotted = true },
      [15] = { underdashed = true },
    })
    command(("enew | call jobstart(['%s'], {'term':v:true})"):format(testprg('tty-test')))
    feed('i')
    screen:expect([[
      tty ready                                         |
      ^                                                  |
                                                        |*4
      {5:-- TERMINAL --}                                    |
    ]])
  end)

  local function descr(title, attr_num, set_attrs_fn)
    local function sub(s)
      local str = s:gsub('NUM', attr_num)
      return str
    end

    describe(title, function()
      before_each(function()
        set_attrs_fn()
        tt.feed_data('text')
        tt.clear_attrs()
        tt.feed_data('text')
      end)

      local function pass_attrs()
        screen:expect(sub([[
          tty ready                                         |
          {NUM:text}text^                                          |
                                                            |*4
          {5:-- TERMINAL --}                                    |
        ]]))
      end

      it('will pass the corresponding attributes', pass_attrs)

      it('will pass the corresponding attributes on scrollback', function()
        pass_attrs()
        local lines = {}
        for i = 1, 8 do
          table.insert(lines, 'line' .. tostring(i))
        end
        table.insert(lines, '')
        tt.feed_data(lines)
        screen:expect([[
          line4                                             |
          line5                                             |
          line6                                             |
          line7                                             |
          line8                                             |
          ^                                                  |
          {5:-- TERMINAL --}                                    |
        ]])
        feed('<c-\\><c-n>gg')
        screen:expect(sub([[
          ^tty ready                                         |
          {NUM:text}textline1                                     |
          line2                                             |
          line3                                             |
          line4                                             |
          line5                                             |
                                                            |
        ]]))
      end)
    end)
  end

  descr('foreground', 1, function()
    tt.set_fg(45)
  end)
  descr('background', 2, function()
    tt.set_bg(46)
  end)
  descr('foreground and background', 3, function()
    tt.set_fg(45)
    tt.set_bg(46)
  end)
  descr('bold, italics, underline and strikethrough', 4, function()
    tt.set_bold()
    tt.set_italic()
    tt.set_underline()
    tt.set_strikethrough()
  end)
  descr('bold and underdouble', 12, function()
    tt.set_bold()
    tt.set_underdouble()
  end)
  descr('italics and undercurl', 13, function()
    tt.set_italic()
    tt.set_undercurl()
  end)
  descr('underdotted #615', 14, function()
    tt.feed_csi('4:4m')
  end)
  descr('underdashed #615', 15, function()
    tt.feed_csi('4:5m')
  end)
end)

it(':terminal highlight has lower precedence than editor #9964', function()
  clear()
  local screen = Screen.new(30, 4, { rgb = true })
  local child_blank_attr = is_os('win') and 'N_child' or 'N_child_blank'
  local child_blank_sep = is_os('win') and '' or '}{N_child_blank:'
  screen:set_default_attr_ids({
    -- "Normal" highlight emitted by the child nvim process.
    N_child = {
      foreground = tonumber('0x7aa6da'),
      background = tonumber('0xe7c547'),
      fg_indexed = true,
      bg_indexed = true,
    },
    N_child_blank = {
      background = tonumber('0xe7c547'),
      bg_indexed = true,
    },
    -- "Search" highlight in the parent nvim process.
    S = { background = Screen.colors.Green, italic = true, foreground = Screen.colors.Red },
    -- "Question" highlight in the parent nvim process.
    -- note: bg is indexed as it comes from the (cterm) child, while fg isn't as it comes from (rgb) parent
    Q = {
      background = tonumber('0xe7c547'),
      bold = true,
      foreground = Screen.colors.SeaGreen4,
      bg_indexed = true,
    },
  })
  -- Child nvim process in :terminal (with cterm colors).
  fn.jobstart({
    n.nvim_prog,
    '-n',
    '-u',
    'NORC',
    '-i',
    'NONE',
    '--cmd',
    nvim_set .. ' notermguicolors',
    '+hi Normal ctermfg=Blue ctermbg=Yellow',
    '+norm! ichild nvim',
    '+norm! oline 2',
  }, {
    term = true,
    env = {
      VIMRUNTIME = os.getenv('VIMRUNTIME'),
    },
  })
  screen:expect(([[
    {N_child:^child nvim%s                    }|
    {N_child:line 2%s                        }|
    {%s:                              }|
                                  |
  ]]):format(child_blank_sep, child_blank_sep, child_blank_attr))
  command('hi Search gui=italic guifg=Red guibg=Green cterm=italic ctermfg=Red ctermbg=Green')
  feed('/nvim<cr>')
  screen:expect(([[
    {N_child:child }{S:^nvim}{%s:                    }|
    {N_child:line 2%s                        }|
    {%s:                              }|
    /nvim                         |
  ]]):format(child_blank_attr, child_blank_sep, child_blank_attr))
  command('syntax keyword Question line')
  screen:expect(([[
    {N_child:child }{S:^nvim}{%s:                    }|
    {Q:line}{N_child: 2%s                        }|
    {%s:                              }|
    /nvim                         |
  ]]):format(child_blank_attr, child_blank_sep, child_blank_attr))
end)

it(':terminal erased cells have only the background color #529', function()
  clear()
  local screen = Screen.new(20, 3, { rgb = true })
  screen:add_extra_attr_ids({
    [100] = {
      foreground = tonumber('0x81a2be'),
      background = tonumber('0xf0c674'),
      fg_indexed = true,
      bg_indexed = true,
    },
    [101] = { background = tonumber('0xf0c674'), bg_indexed = true },
  })
  local chan = api.nvim_open_term(0, {})
  -- Erased cells drop the foreground; spaces written by the program keep it.
  api.nvim_chan_send(chan, '\027[34;43merased\027[K\r\nspaces  \027[K')
  screen:expect([[
    {100:^erased}{101:              }|
    {100:spaces  }{101:            }|
                        |
  ]])
end)

it(':terminal draws rapid blink (SGR 6) as blink #616', function()
  clear()
  local screen = Screen.new(20, 3)
  local chan = api.nvim_open_term(0, {})
  api.nvim_chan_send(chan, '\027[6mH\027[0m \027[5mI\027[0m \027[6;25mJ\027[0m')
  screen:expect([[
    ^H I J               |
                        |*2
  ]])
  -- Screen tests don't compare blink, so read the drawn cells' attributes.
  eq({ blink = true }, api.nvim__inspect_cell(1, 0, 0)[2])
  eq({ blink = true }, api.nvim__inspect_cell(1, 0, 2)[2])
  eq({}, api.nvim__inspect_cell(1, 0, 4)[2])
end)

it(':terminal draws the underline color (SGR 58) #614', function()
  clear()
  local screen = Screen.new(30, 3)
  screen:add_extra_attr_ids({
    [100] = { underline = true, special = Screen.colors.Red1 },
    [101] = { underline = true },
  })
  local chan = api.nvim_open_term(0, {})
  -- With semicolons, the color's parameters aren't attributes of their own: 5 isn't blink, 0
  -- doesn't reset E's bold, and 100 isn't a background color.
  api.nvim_chan_send(
    chan,
    '\027[4;58;5;196mC\027[0m \027[4;58:2::255:0:0mD\027[0m \027[1;58;2;255;0;0mE\027[0m'
      .. ' \027[58;5;100mF\027[0m \027[4;58;5;196;59mG\027[0m'
  )
  screen:expect([[
    {100:^C} {100:D} {5:E} F {101:G}                     |
                                  |*2
  ]])
end)

it(':terminal keeps the underline color in the scrollback and through a resize #614', function()
  clear()
  local screen = Screen.new(30, 4)
  screen:add_extra_attr_ids({ [100] = { underline = true, special = Screen.colors.Red1 } })
  local chan = api.nvim_open_term(0, {})
  api.nvim_chan_send(chan, '\027[4;58;5;196mcolor\027[0m' .. ('\r\nline'):rep(5))
  -- "color" has scrolled into the scrollback.
  screen:expect([[
    {100:^color}                         |
    line                          |*2
                                  |
  ]])
  -- A taller terminal takes it back from the scrollback.
  screen:try_resize(30, 8)
  screen:expect([[
    {100:^color}                         |
    line                          |*5
                                  |*2
  ]])
end)

-- As kitty, foot and VTE do; upstream's reply leaves the underline color out.
it(':terminal reports the underline color in a DECRQSS SGR reply #632', function()
  clear()
  local chan = exec_lua(function()
    _G.input = {}
    return vim.api.nvim_open_term(0, {
      on_input = function(_, _, _, data)
        table.insert(_G.input, data)
      end,
    })
  end)
  api.nvim_chan_send(chan, '\027[58;5;100m\027P$qm\027\\\027[0;4;58:2::1:2:3m\027P$qm\027\\')
  retry(nil, nil, function()
    eq(
      '\027P1$r0;58:5:100m\027\\\027P1$r0;4;58:2::1:2:3m\027\\',
      table.concat(exec_lua('return _G.input'))
    )
  end)
end)

it(':terminal ignores SGR it does not draw and orders the DECRQSS SGR reply #773', function()
  clear()
  local chan = exec_lua(function()
    _G.input = {}
    return vim.api.nvim_open_term(0, {
      on_input = function(_, _, _, data)
        table.insert(_G.input, data)
      end,
    })
  end)
  local replies = {}
  for _, case in ipairs({
    -- Overline follows the underline, before blink, reverse, conceal and strikethrough.
    { '1;2;3;4;5;7;8;9;53', '0;1;2;3;4;53;5;7;8;9' },
    { '53;31;44', '0;53;31;44' },
    { '4:3;53;31', '0;4:3;53;31' },
    -- A double underline is written as `4:2`, whether SGR 21 or SGR 4:2 set it.
    { '21;53', '0;4:2;53' },
    { '4:2', '0;4:2' },
    -- Alternate fonts and superscript and subscript are ignored, DECSGR included.
    { '1;11', '0;1' },
    { '19;73', '0' },
    { '74', '0' },
  }) do
    api.nvim_chan_send(chan, '\027[0;' .. case[1] .. 'm\027P$qm\027\\')
    table.insert(replies, '\027P1$r' .. case[2] .. 'm\027\\')
  end
  api.nvim_chan_send(chan, '\027[0m\027[?5m\027P$qm\027\\\027[?24m\027P$qm\027\\')
  table.insert(replies, '\027P1$r0m\027\\\027P1$r0m\027\\')
  retry(nil, nil, function()
    eq(table.concat(replies), table.concat(exec_lua('return _G.input')))
  end)
end)

it('CursorLine and CursorColumn work in :terminal buffer in Normal mode', function()
  clear()
  local screen = Screen.new(50, 7)
  screen:add_extra_attr_ids({ [100] = { background = Screen.colors.Gray90, reverse = true } })
  command(("enew | call jobstart(['%s'], {'term':v:true})"):format(testprg('tty-test')))
  screen:expect([[
    ^tty ready                                         |
                                                      |*6
  ]])
  tt.feed_data((' foobar'):rep(30))
  screen:expect([[
    ^tty ready                                         |
     foobar foobar foobar foobar foobar foobar foobar |
    foobar foobar foobar foobar foobar foobar foobar f|
    oobar foobar foobar foobar foobar foobar foobar fo|
    obar foobar foobar foobar foobar foobar foobar foo|
    bar foobar                                        |
                                                      |
  ]])
  command('set cursorline cursorcolumn')
  feed('j10w')
  -- The output is one line, which the window wraps as it wraps any line, where upstream has a line
  -- for each row (#971). As in any buffer, 'cursorline' highlights all its rows, and 'cursorcolumn'
  -- the cursor's column of each line, which the first line doesn't reach.
  screen:expect([[
    tty ready                                         |
    {21: foobar foobar foobar foobar foobar foobar foobar }|
    {21:foobar foobar ^foobar foobar foobar foobar foobar f}|
    {21:oobar foobar foobar foobar foobar foobar foobar fo}|
    {21:obar foobar foobar foobar foobar foobar foobar foo}|
    {21:bar foobar                                        }|
                                                      |
  ]])
  -- Entering terminal mode disables 'cursorline' and 'cursorcolumn'.
  feed('i')
  screen:expect([[
    tty ready                                         |
     foobar foobar foobar foobar foobar foobar foobar |
    foobar foobar foobar foobar foobar foobar foobar f|
    oobar foobar foobar foobar foobar foobar foobar fo|
    obar foobar foobar foobar foobar foobar foobar foo|
    bar foobar^                                        |
    {5:-- TERMINAL --}                                    |
  ]])
  -- Leaving terminal mode restores old values.
  feed([[<C-\><C-N>]])
  screen:expect([[
    tty ready                                         |
    {21: foobar foobar foobar foobar foobar foobar foobar }|
    {21:foobar foobar foobar foobar foobar foobar foobar f}|
    {21:oobar foobar foobar foobar foobar foobar foobar fo}|
    {21:obar foobar foobar foobar foobar foobar foobar foo}|
    {21:bar fooba^r                                        }|
                                                      |
  ]])

  -- CursorLine and CursorColumn are combined with terminal colors.
  tt.set_reverse()
  tt.feed_data(' foobar')
  tt.clear_attrs()
  screen:expect([[
    tty ready                                         |
    {21: foobar foobar foobar foobar foobar foobar foobar }|
    {21:foobar foobar foobar foobar foobar foobar foobar f}|
    {21:oobar foobar foobar foobar foobar foobar foobar fo}|
    {21:obar foobar foobar foobar foobar foobar foobar foo}|
    {21:bar fooba^r}{100: foobar}{21:                                 }|
                                                      |
  ]])
  feed('2gg15|')
  screen:expect([[
    tty ready     {21: }                                   |
    {21: foobar foobar^ foobar foobar foobar foobar foobar }|
    {21:foobar foobar foobar foobar foobar foobar foobar f}|
    {21:oobar foobar foobar foobar foobar foobar foobar fo}|
    {21:obar foobar foobar foobar foobar foobar foobar foo}|
    {21:bar foobar}{100: foobar}{21:                                 }|
                                                      |
  ]])

  -- Set bg color to red
  tt.feed_csi('48;2;255:0:0m')
  tt.feed_data(' foobar')
  tt.clear_attrs()
  feed('2gg20|')

  -- Terminal color has higher precedence
  screen:expect([[
    tty ready          {21: }                              |
    {21: foobar foobar foob^ar foobar foobar foobar foobar }|
    {21:foobar foobar foobar foobar foobar foobar foobar f}|
    {21:oobar foobar foobar foobar foobar foobar foobar fo}|
    {21:obar foobar foobar foobar foobar foobar foobar foo}|
    {21:bar foobar}{100: foobar}{30: foobar}{21:                          }|
                                                      |
  ]])
  feed('G$')
  screen:expect([[
    tty ready                                         |
    {21: foobar foobar foobar foobar foobar foobar foobar }|
    {21:foobar foobar foobar foobar foobar foobar foobar f}|
    {21:oobar foobar foobar foobar foobar foobar foobar fo}|
    {21:obar foobar foobar foobar foobar foobar foobar foo}|
    {21:bar foobar}{100: foobar}{30: fooba^r}{21:                          }|
                                                      |
  ]])
end)

describe(':terminal highlight forwarding', function()
  local screen

  before_each(function()
    clear()
    screen = Screen.new(50, 7)
    screen:set_rgb_cterm(true)
    screen:set_default_attr_ids({
      [1] = { { bold = true }, { bold = true } },
      [2] = { { fg_indexed = true, foreground = tonumber('0xf0c674') }, { foreground = 3 } },
      [3] = { { foreground = tonumber('0xff8000') }, {} },
      [4] = { { undercurl = true, special = tonumber('0xf08f68') }, { undercurl = true } },
      [5] = { { undercurl = true }, { undercurl = true } },
      [6] = { { foreground = tonumber('0x123456') }, { foreground = 3 } },
    })
    command(("enew | call jobstart(['%s'], {'term':v:true})"):format(testprg('tty-test')))
    feed('i')
    screen:expect([[
      tty ready                                         |
      ^                                                  |
                                                        |*4
      {1:-- TERMINAL --}                                    |
    ]])
  end)

  it('will handle colored underline', function()
    tt.set_undercurl()
    tt.feed_termcode('[58:2::240:143:104m')
    tt.feed_data('color')
    tt.feed_termcode('[59m')
    tt.feed_data('plain')
    tt.clear_attrs()
    screen:expect([[
      tty ready                                         |
      {4:color}{5:plain}^                                        |
                                                        |*4
      {1:-- TERMINAL --}                                    |
    ]])
  end)

  it('will handle cterm and rgb attributes', function()
    skip(is_os('win'))
    tt.set_fg(3)
    tt.feed_data('text')
    tt.feed_termcode('[38:2:255:128:0m')
    tt.feed_data('color')
    tt.clear_attrs()
    tt.feed_data('text')
    screen:expect([[
      tty ready                                         |
      {2:text}{3:color}text^                                     |
                                                        |*4
      {1:-- TERMINAL --}                                    |
    ]])
    -- A palette color changed by the program (OSC 4) isn't drawn from the UI palette.
    tt.feed_termcode(']4;3;rgb:12/34/56\027\\')
    tt.set_fg(3)
    tt.feed_data('new')
    tt.clear_attrs()
    screen:expect([[
      tty ready                                         |
      {6:text}{3:color}text{6:new}^                                  |
                                                        |*4
      {1:-- TERMINAL --}                                    |
    ]])
  end)

  it('handles truecolor SGR with a colour space id', function()
    skip(is_os('win'))
    tt.feed_termcode('[38:2::255:128:0m')
    tt.feed_data('color')
    tt.clear_attrs()
    tt.feed_data('text')
    screen:expect([[
      tty ready                                         |
      {3:color}text^                                         |
                                                        |*4
      {1:-- TERMINAL --}                                    |
    ]])
  end)
end)

--- @param buflocal boolean
local function test_term_hl_custom_palette(buflocal)
  local screen

  before_each(function()
    clear()
    screen = Screen.new(50, 7, { rgb = true })
    command('enew')
    if buflocal then
      api.nvim_buf_set_var(0, 'terminal_color_3', '#123456')
    else
      api.nvim_set_var('terminal_color_3', '#123456')
    end
    screen:add_extra_attr_ids({
      [100] = { foreground = tonumber('0x123456') },
      [101] = { underline = true, special = tonumber('0x123456') },
    })
  end)

  it('will use the custom color with jobstart()', function()
    command(("call jobstart(['%s'], {'term': v:true})"):format(testprg('tty-test')))
    feed('i')
    screen:expect([[
      tty ready                                         |
      ^                                                  |
                                                        |*4
      {5:-- TERMINAL --}                                    |
    ]])
    tt.set_fg(3)
    tt.feed_data('text')
    tt.clear_attrs()
    tt.feed_data('text')
    screen:expect([[
      tty ready                                         |
      {100:text}text^                                          |
                                                        |*4
      {5:-- TERMINAL --}                                    |
    ]])
  end)

  it('will use the custom color for an indexed underline color #614', function()
    local chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(chan, '\027[4;58;5;3mtext\027[0mtext')
    screen:expect([[
      {101:^text}text                                          |
                                                        |*6
    ]])
  end)

  it('will use the custom color with nvim_open_term() in non-curbuf', function()
    local oldbuf = api.nvim_get_current_buf()
    command('set laststatus=0 | vnew')
    local chan = api.nvim_open_term(oldbuf, {})
    api.nvim_chan_send(chan, '\027[38;5;3mtext\027[0;10mtext')
    screen:expect([[
      ^                         │{100:text}text                |
      {1:~                        }│                        |*5
                                                        |
    ]])
  end)
end

describe(':terminal highlight with custom palette', function()
  describe('using g:termimal_color_*', function()
    test_term_hl_custom_palette(false)
  end)

  describe('using b:termimal_color_*', function()
    test_term_hl_custom_palette(true)
  end)

  it('will not UAF after converting invalid value #42868', function()
    command("let g:terminal_color_0 = ['red']")
    -- note: there is no warning for invalid value, it is just ignored
    command(("call jobstart(['%s'], {'term': v:true})"):format(testprg('tty-test')))
    eq('red', eval('g:terminal_color_0[0]'))
  end)
end)

-- As in libghostty-vt, OSC 4 sets and queries palette colors, and OSC 104 restores them (#561).
describe(':terminal palette', function()
  local screen
  local chan --- @type integer

  before_each(function()
    clear()
    screen = Screen.new(50, 7)
    screen:set_rgb_cterm(true)
    screen:set_default_attr_ids({
      [1] = { { fg_indexed = true, foreground = tonumber('0xcc6666') }, { foreground = 1 } },
      [2] = { { foreground = tonumber('0x123456') }, { foreground = 1 } },
      [3] = { { bg_indexed = true, background = tonumber('0x81a2be') }, { background = 4 } },
      [4] = { { background = tonumber('0x654321') }, { background = 4 } },
    })
  end)

  local function open_term()
    chan = exec_lua(function()
      _G.input = ''
      _G.requests = {}
      vim.api.nvim_create_autocmd('TermRequest', {
        callback = function(ev)
          table.insert(_G.requests, ev.data.sequence)
        end,
      })
      return vim.api.nvim_open_term(0, {
        on_input = function(_, _, _, data)
          _G.input = _G.input .. data
        end,
      })
    end)
  end

  it('forwards a palette color that the program changed as RGB', function()
    open_term()
    api.nvim_chan_send(chan, '\027[31mA\027[m\027[44mB\027[m')
    screen:expect([[
      {1:^A}{3:B}                                                |
                                                        |*6
    ]])
    api.nvim_chan_send(chan, '\027]4;1;#123456;4;#654321\027\\\027[31mC\027[m\027[44mD\027[m')
    screen:expect([[
      {2:^A}{4:B}{2:C}{4:D}                                              |
                                                        |*6
    ]])
    api.nvim_chan_send(chan, '\027]104\007E')
    screen:expect([[
      {1:^A}{3:B}{1:C}{3:D}E                                             |
                                                        |*6
    ]])
  end)

  -- kitty's color protocol, OSC 21, sets and restores the same palette (#808).
  it('draws the colors that OSC 21 sets and restores', function()
    open_term()
    api.nvim_chan_send(chan, '\027[31mA\027[m\027[44mB\027[m')
    screen:expect([[
      {1:^A}{3:B}                                                |
                                                        |*6
    ]])
    api.nvim_chan_send(chan, '\027]21;1=#123456;4=rgb:65/43/21\027\\')
    screen:expect([[
      {2:^A}{4:B}                                                |
                                                        |*6
    ]])
    api.nvim_chan_send(chan, '\027]21;1;04\007')
    screen:expect([[
      {1:^A}{3:B}                                                |
                                                        |*6
    ]])
  end)

  -- Upstream draws a cell in a changed color only when the program writes more output, and a
  -- history line never; Nero, like xterm, draws them again at once.
  it('draws the cells in a changed color again at once, in history too', function()
    open_term()
    api.nvim_chan_send(chan, '\027[31mH0\027[m\r\nS1 \027[44mbg\027[m\r\na\r\nb\r\nc\r\nd\r\ne')
    retry(nil, nil, function()
      eq({ 'H0', 'S1 bg', 'a', 'b', 'c', 'd', 'e' }, api.nvim_buf_get_lines(0, 0, -1, false))
    end)
    command('normal! gg')
    screen:expect([[
      {1:^H0}                                                |
      S1 {3:bg}                                             |
      a                                                 |
      b                                                 |
      c                                                 |
      d                                                 |
                                                        |
    ]])
    api.nvim_chan_send(chan, '\027]4;1;#123456;4;#654321\007')
    screen:expect([[
      {2:^H0}                                                |
      S1 {4:bg}                                             |
      a                                                 |
      b                                                 |
      c                                                 |
      d                                                 |
                                                        |
    ]])
    api.nvim_chan_send(chan, '\027]104;4\007')
    screen:expect([[
      {2:^H0}                                                |
      S1 {3:bg}                                             |
      a                                                 |
      b                                                 |
      c                                                 |
      d                                                 |
                                                        |
    ]])
    api.nvim_chan_send(chan, '\027[!p')
    screen:expect([[
      {1:^H0}                                                |
      S1 {3:bg}                                             |
      a                                                 |
      b                                                 |
      c                                                 |
      d                                                 |
                                                        |
    ]])
  end)

  it('answers queries, which TermRequest still reports', function()
    open_term()
    api.nvim_chan_send(chan, '\027]4;1;?;4;?\007\027]4;1;#123456\007\027]4;1;?\027\\')
    retry(nil, nil, function()
      eq(
        '\027]4;1;rgb:cccc/6666/6666\007\027]4;4;rgb:8181/a2a2/bebe\007'
          .. '\027]4;1;rgb:1212/3434/5656\027\\',
        exec_lua('return _G.input')
      )
      eq({ '\027]4;1;?;4;?', '\027]4;1;#123456', '\027]4;1;?' }, exec_lua('return _G.requests'))
    end)
  end)

  -- A string that sets every color, which xterm and kitty accept, is applied (#815). Neovim
  -- master ignores a color string with more than 2048 bytes after its number.
  it('applies a string that sets every color #815', function()
    open_term()
    -- OSC 4 in `rgb:` form: 4,241 bytes of sets.
    local osc4 = {}
    for i = 0, 255 do
      table.insert(osc4, ('%d;rgb:%02x/00/00'):format(i, i))
    end
    -- OSC 21 with every key, `rgbi:` components of 17 significant digits with an exponent, and
    -- alpha values: 21,359 bytes of sets, the longest form measured in #815.
    local function rgbi(r, g, b)
      return ('rgbi:%.16e/%.16e/%.16e'):format(r / 255, g / 255, b / 255)
    end
    local osc21 = {}
    for i = 0, 255 do
      table.insert(osc21, ('%d=%s'):format(i, rgbi(0, i, 0)))
    end
    for _, key in ipairs({
      'foreground',
      'background',
      'selection_background',
      'selection_foreground',
      'cursor',
      'cursor_text',
      'visual_bell',
    }) do
      table.insert(osc21, key .. '=' .. rgbi(1, 2, 3))
    end
    for i = 1, 7 do
      table.insert(osc21, ('transparent_background_color%d=%s@%.16e'):format(i, rgbi(1, 2, 3), 0.5))
    end
    api.nvim_chan_send(
      chan,
      '\027]4;'
        .. table.concat(osc4, ';')
        .. ';1;?;255;?\007\027]21;'
        .. table.concat(osc21, ';')
        .. ';1=?;255=?;foreground=?\007'
    )
    retry(nil, nil, function()
      eq(
        '\027]4;1;rgb:0101/0000/0000\007\027]4;255;rgb:ffff/0000/0000\007'
          .. '\027]21;1=rgb:00/01/00;255=rgb:00/ff/00;foreground=rgb:01/02/03\007',
        exec_lua('return _G.input')
      )
    end)
  end)

  -- As in xterm; upstream reads `#fff` as ffffff, `rgb:8000/8000/8000` as 7f7f7f and
  -- `rgbi:0.5/0.25/1` as 7f3fff, accepts `123456`, and rejects `RGB:12/34/56`.
  it('reads a color specification as XParseColor does', function()
    open_term()
    api.nvim_chan_send(
      chan,
      '\027]4;1;#fff;2;rgb:8000/8000/8000;3;RGB:12/34/56;4;rgbi:0.5/0.25/1;5;123456;6;red\007'
        .. '\027]4;1;?;2;?;3;?;4;?;5;?;6;?\007'
        .. '\027]10;#fff\007\027]10;?\007\027]10;123456\007\027]10;?\007'
    )
    retry(nil, nil, function()
      eq(
        '\027]4;1;rgb:f0f0/f0f0/f0f0\007\027]4;2;rgb:8080/8080/8080\007'
          .. '\027]4;3;rgb:1212/3434/5656\007\027]4;4;rgb:8080/4040/ffff\007'
          .. '\027]4;5;rgb:b2b2/9494/bbbb\007\027]4;6;rgb:8a8a/bebe/b7b7\007'
          .. '\027]10;rgb:f0f0/f0f0/f0f0\007\027]10;rgb:f0f0/f0f0/f0f0\007',
        exec_lua('return _G.input')
      )
    end)
  end)

  it('restores g:terminal_color_N with OSC 104, DECSTR and RIS', function()
    api.nvim_set_var('terminal_color_1', '#abcdef')
    open_term()
    local query = '\027]4;1;?\007'
    local set = '\027]4;1;red\007'
    api.nvim_chan_send(
      chan,
      query
        .. set
        .. query
        .. '\027]104;1\007'
        .. query
        .. set
        .. '\027[!p'
        .. query
        .. set
        .. '\027c'
        .. query
    )
    local custom = '\027]4;1;rgb:abab/cdcd/efef\007'
    retry(nil, nil, function()
      eq(
        custom .. '\027]4;1;rgb:ffff/0000/0000\007' .. custom .. custom .. custom,
        exec_lua('return _G.input')
      )
    end)
  end)
end)

-- With 'termguicolors', the foreground and background that a program sets with OSC 10, 11 or 21
-- draw the cells in the default colors, as xterm draws them, until the program restores them.
-- Upstream only reports them (#809).
describe(':terminal default colors', function()
  local screen
  local chan --- @type integer

  before_each(function()
    clear()
    screen = Screen.new(20, 4)
    screen:add_extra_attr_ids({
      [100] = { foreground = tonumber('0xff0000'), background = tonumber('0x0000ff') },
      [101] = {
        fg_indexed = true,
        foreground = tonumber('0xcc6666'),
        background = tonumber('0x0000ff'),
      },
      [102] = { fg_indexed = true, foreground = tonumber('0xcc6666') },
      [103] = { foreground = tonumber('0x00ff00'), background = tonumber('0x000080') },
      [104] = {
        fg_indexed = true,
        foreground = tonumber('0xcc6666'),
        background = tonumber('0x000080'),
      },
      [105] = { foreground = tonumber('0xffffff'), background = tonumber('0x008000') },
      [106] = {
        fg_indexed = true,
        foreground = tonumber('0xcc6666'),
        background = tonumber('0x008000'),
      },
      [107] = { foreground = tonumber('0x00ff00'), background = tonumber('0x0000ff') },
      [108] = { foreground = tonumber('0xff0000'), background = tonumber('0xffff00') },
    })
    chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(chan, 'ab\027[31mc\027[m')
  end)

  it('draws the default colors that OSC 10, 11 and 21 set #809', function()
    local plain = [[
      ^ab{102:c}                 |
                          |*3
    ]]
    screen:expect(plain)
    -- Without 'termguicolors', only the replies change.
    api.nvim_chan_send(chan, '\027]10;#ff0000\007\027]11;#0000ff\007')
    screen:expect_unchanged()
    -- Text, blank cells and the rest of each row; a color that the text sets stays.
    command('set termguicolors')
    local drawn = [[
      {100:^ab}{101:c}{100:                 }|
      {100:                    }|*2
                          |
    ]]
    screen:expect(drawn)
    -- History lines too.
    api.nvim_chan_send(chan, '\r\n1\r\n2\r\n3')
    retry(nil, nil, function()
      eq({ 'abc', '1', '2', '3' }, api.nvim_buf_get_lines(0, 0, -1, false))
    end)
    screen:expect([[
      {100:^ab}{101:c}{100:                 }|
      {100:1                   }|
      {100:2                   }|
                          |
    ]])
    -- DECSTR keeps them, as it keeps the replies.
    api.nvim_chan_send(chan, '\027[!p')
    screen:expect_unchanged()
    api.nvim_chan_send(chan, '\027]110\007\027]111\007')
    screen:expect([[
      ^ab{102:c}                 |
      1                   |
      2                   |
                          |
    ]])
    api.nvim_chan_send(chan, '\027]21;foreground=#00ff00;background=#000080\007')
    screen:expect([[
      {103:^ab}{104:c}{103:                 }|
      {103:1                   }|
      {103:2                   }|
                          |
    ]])
    -- A key without a value restores the default.
    api.nvim_chan_send(chan, '\027]21;foreground;background\007')
    screen:expect([[
      ^ab{102:c}                 |
      1                   |
      2                   |
                          |
    ]])
  end)

  it('draws them to the end of a history row narrower than the terminal #809', function()
    command('set termguicolors')
    api.nvim_chan_send(chan, '\027]10;#ff0000\007\027]11;#0000ff\007\r\n1\r\n2\r\n3')
    retry(nil, nil, function()
      eq({ 'abc', '1', '2', '3' }, api.nvim_buf_get_lines(0, 0, -1, false))
    end)
    -- History keeps the row's 20 cells; the rest of the row has the default colors too, up to the
    -- terminal's width, so each line is drawn again once the terminal has resized (#920).
    screen:try_resize(26, 4)
    screen:expect([[
      {100:^ab}{101:c}{100:                       }|
      {100:1                         }|
      {100:2                         }|
                                |
    ]])
  end)

  it("takes precedence over the window's Normal #809", function()
    command('set termguicolors')
    command('highlight Foo guifg=#ffffff guibg=#008000')
    command('setlocal winhighlight=Normal:Foo')
    screen:expect([[
      {105:^ab}{106:c}{105:                 }|
      {105:                    }|*2
                          |
    ]])
    api.nvim_chan_send(chan, '\027]10;#ff0000\007\027]11;#0000ff\007')
    screen:expect([[
      {100:^ab}{101:c}{100:                 }|
      {100:                    }|*2
                          |
    ]])
  end)

  -- The cells without attributes or colors of their own share one attribute per line; a cell whose
  -- text sets only its foreground or only its background is not one of them.
  it('keeps an RGB foreground or background that the text sets #809', function()
    command('set termguicolors')
    api.nvim_chan_send(chan, '\027[38;2;0;255;0md\027[m\027[48;2;255;255;0me\027[m')
    api.nvim_chan_send(chan, '\027]10;#ff0000\007\027]11;#0000ff\007')
    screen:expect([[
      {100:^ab}{101:c}{107:d}{108:e}{100:               }|
      {100:                    }|*2
                          |
    ]])
  end)
end)

describe(':terminal', function()
  before_each(clear)

  it('can display URLs', function()
    local screen = Screen.new(50, 7)
    screen:add_extra_attr_ids({ [100] = { url = 'https://example.com' } })
    local chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(
      chan,
      'This is an \027]8;;https://example.com\027\\example\027]8;;\027\\ of a link'
    )
    screen:expect([[
      ^This is an {100:example} of a link                      |
                                                        |*6
    ]])
    -- Also works if OSC 8 is split into multiple fragments.
    api.nvim_chan_send(chan, '\nThis is another \027]8;;https')
    n.poke_eventloop()
    api.nvim_chan_send(chan, '://')
    n.poke_eventloop()
    api.nvim_chan_send(chan, 'example')
    n.poke_eventloop()
    api.nvim_chan_send(chan, '.com\027\\EXAMPLE\027]8;;\027\\ of a link')
    screen:expect([[
      ^This is an {100:example} of a link                      |
      This is another {100:EXAMPLE} of a link                 |
                                                        |*5
    ]])
  end)

  it('keeps DEL in a URL, as upstream does #620', function()
    local screen = Screen.new(50, 3)
    screen:add_extra_attr_ids({ [100] = { url = 'http://ex\127ample.com/' } })
    local chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(chan, '\027]8;;http://ex\127ample.com/\027\\L\027]8;;\027\\ink')
    screen:expect([[
      {100:^L}ink                                              |
                                                        |*2
    ]])
  end)

  it('keeps the colors on their text with inline virtual text #914', function()
    local screen = Screen.new(30, 4, { rgb = false })
    screen:add_extra_attr_ids({ [100] = { foreground = 45 }, [101] = { background = 46 } })
    local chan = api.nvim_open_term(0, {})
    -- 'a', U+00FC (two bytes) and U+5B57 (three bytes, two cells), then red text and cells erased
    -- with a background.
    api.nvim_chan_send(chan, 'a\195\188\229\173\151\027[38;5;45mRED\027[48;5;46m\027[K\027[m')
    screen:expect([[
      ^aü字{100:RED}{101:                       }|
                                    |*3
    ]])
    local ns = api.nvim_create_namespace('test')
    api.nvim_buf_set_extmark(0, ns, 0, 0, { virt_text = { { 'XXXX' } }, virt_text_pos = 'inline' })
    api.nvim_buf_set_extmark(0, ns, 0, 3, { virt_text = { { 'YY' } }, virt_text_pos = 'inline' })
    screen:expect([[
      XXXX^aüYY字{100:RED}{101:                 }|
                                    |*3
    ]])
    -- The same row in history.
    api.nvim_chan_send(chan, '\r\n\r\n\r\n')
    retry(nil, nil, function()
      eq(4, api.nvim_buf_line_count(0))
    end)
    screen:expect_unchanged()
  end)

  it('draws colors past column 1024 #915', function()
    Screen.new(1100, 3, { rgb = false })
    local chan = api.nvim_open_term(0, {})
    -- Red text at columns 1 and 1050, and a cell erased with a background at column 1100.
    api.nvim_chan_send(chan, '\027[38;5;45mR\027[1050GS\027[m\027[1100G\027[48;5;46m\027[K\027[m')
    -- A row whose text the line cuts after 907 cells of 9 bytes ('e' and four combining
    -- characters), the first to reach the line's limit, then cells erased with a background from
    -- column 1001.
    local cluster = 'e\204\129\204\128\204\130\204\131'
    api.nvim_chan_send(chan, '\r\n' .. cluster:rep(1000) .. '\027[48;5;46m\027[K\027[m')
    -- Colors 45 and 46 of the 256-color palette are #00d7ff and #00ff00.
    local fg = { fg_indexed = true, foreground = 0x00d7ff }
    local bg = { bg_indexed = true, background = 0x00ff00 }
    retry(nil, nil, function()
      command('redraw')
      eq({ 'R', fg }, { unpack(api.nvim__inspect_cell(1, 0, 0), 1, 2) })
      eq({ 'S', fg }, { unpack(api.nvim__inspect_cell(1, 0, 1049), 1, 2) })
      eq({ ' ', bg }, { unpack(api.nvim__inspect_cell(1, 0, 1099), 1, 2) })
      eq(907 * #cluster, #api.nvim_buf_get_lines(0, 1, 2, true)[1])
      eq({ ' ', {} }, { unpack(api.nvim__inspect_cell(1, 1, 950), 1, 2) })
      eq({ ' ', bg }, { unpack(api.nvim__inspect_cell(1, 1, 1050), 1, 2) })
    end)
  end)

  it('zoomout with large horizontal output #30374', function()
    skip(is_os('win'))

    -- Start terminal smaller.
    local screen = Screen.new(50, 50, { rgb = false })
    feed([[:terminal<cr>]])
    local job = eval('b:terminal_job_id')

    -- Generate very wide output.
    feed('ifor i in $(seq 1 10000); do echo -n $i; done\r\n')

    -- Make terminal big.
    screen:try_resize(5000, 5000)
    command('call jobresize(b:terminal_job_id, 5000, 5000)')

    assert_alive()
    screen:try_resize(50, 50)
    command('call jobresize(b:terminal_job_id, 50, 50)')
    -- Wait in the request that sends "exit": jobwait() returns -3 once
    -- the editor has processed the job's exit.
    eq(
      { 0 },
      n.exec_lua(function()
        vim.fn.chansend(job, 'exit\n')
        return vim.fn.jobwait({ job }, 30000)
      end)
    )
    eq(0, n.quit_wait(30000))
  end)
end)

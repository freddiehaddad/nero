local n = require('test.functional.testnvim')()
local t = require('test.testutil')

local describe, it, before_each = t.describe, t.it, t.before_each
local api = n.api
local assert_alive = n.assert_alive
local clear = n.clear
local command = n.command
local exec_lua = n.exec_lua

local OSC_PREFIX = string.char(0x1b, 0x5d)
local BEL = string.char(0x07)
local ST = string.char(0x1b, 0x5c)
local NUL = string.char(0x00)

describe(':terminal', function()
  before_each(clear)

  it('handles invalid OSC terminators #30084', function()
    local chan = api.nvim_open_term(0, {})
    api.nvim_chan_send(chan, '\027]8;;https://example.com\027\\Example\027]8;;\027\n')
    assert_alive()
  end)

  it('handles OSC-2 title setting', function()
    -- OSC-2 should set title.
    local chan = api.nvim_open_term(0, {})
    local input = OSC_PREFIX .. '2;This title set with OSC 2' .. BEL
    api.nvim_chan_send(chan, input)
    --- @type string
    local term_title = api.nvim_buf_get_var(0, 'term_title')
    t.eq('This title set with OSC 2', term_title)
    assert_alive()
  end)

  it('handles OSC-0 title and icon setting', function()
    -- OSC-0 should set title and icon name to the same string. We currently ignore the icon name,
    -- but the title should still be reflected.
    local chan = api.nvim_open_term(0, {})
    local input = OSC_PREFIX .. '0;This title set with OSC 0' .. BEL
    api.nvim_chan_send(chan, input)
    --- @type string
    local term_title = api.nvim_buf_get_var(0, 'term_title')
    t.eq('This title set with OSC 0', term_title)
    assert_alive()
  end)

  it('handles control character following OSC prefix #34028', function()
    local chan = api.nvim_open_term(0, {})
    -- In order to test for the crash found in #34028 we need a ctrl char following the OSC_PREFIX
    -- which causes `string_fragment()` to be called while in OSC_COMMAND mode, this caused
    -- initial_string to be flipped back to false. At the end we need two more non-BEL control
    -- characters, one to write into the 1 byte buffer, then another to trigger the callback one
    -- more time so that realloc notices that it's internal data has been overwritten.
    local input = OSC_PREFIX .. NUL .. '0;aaaaaaaaaaaaaaaaaaaaaaaaaaa' .. NUL .. NUL
    api.nvim_chan_send(chan, input)
    assert_alive()

    -- On some platforms such as MacOS we need a longer string to reproduce the crash from #34028.
    input = OSC_PREFIX .. NUL .. '0;'
    for _ = 1, 256 do
      input = input .. 'a'
    end
    input = input .. NUL .. NUL
    api.nvim_chan_send(chan, input)
    assert_alive()
  end)

  it('uses terminator matching query for OSC TermRequest #37018', function()
    local chan = api.nvim_open_term(0, {})
    exec_lua([[
      vim.api.nvim_create_autocmd("TermRequest", {
        callback = function(ev)
          _G.osc10_response = {sequence = ev.data.sequence, terminator = ev.data.terminator }
        end
      })
    ]])

    local function send_osc_with_terminator(terminator)
      local input = OSC_PREFIX .. '10;?' .. terminator
      api.nvim_chan_send(chan, input)
    end

    send_osc_with_terminator(BEL)
    --- @type string
    t.eq(
      { sequence = OSC_PREFIX .. '10;?', terminator = BEL },
      exec_lua([[return _G.osc10_response]])
    )

    send_osc_with_terminator(ST)
    --- @type string
    t.eq(
      { sequence = OSC_PREFIX .. '10;?', terminator = ST },
      exec_lua([[return _G.osc10_response]])
    )
  end)

  it('does not leak pending TermRequest on buffer destroy #39332', function()
    -- Send all OSC sequences in one exec_lua so that the event loop does not drain between the sends.
    exec_lua(function(prefix, st)
      local buf = vim.api.nvim_create_buf(false, true)
      local chan = vim.api.nvim_open_term(buf, {})
      vim.api.nvim_create_autocmd('TermRequest', { buffer = buf, callback = function() end })
      vim.api.nvim_chan_send(chan, prefix .. '7;file:///a' .. st)
      vim.api.nvim_chan_send(chan, prefix .. '7;file:///b' .. st)
      vim.api.nvim_buf_delete(buf, { force = true })
    end, OSC_PREFIX, ST)
    assert_alive()
  end)

  describe('CSI parameters', function()
    --- Sends `out1`, `out2` and `abcdef` to a terminal 4 rows high, moves the cursor onto `f`,
    --- then sends `seq` and `Z`, and returns the lines.
    local function lines_after(seq)
      clear()
      command('resize 4')
      local chan = api.nvim_open_term(0, {})
      api.nvim_chan_send(chan, 'out1\r\nout2\r\nabcdef\027[D' .. seq .. 'Z')
      local lines
      t.retry(nil, nil, function()
        lines = api.nvim_buf_get_lines(0, 0, -1, true)
        t.neq(nil, table.concat(lines):find('Z'))
      end)
      return lines
    end

    --- Sends `setup`, then `query`, and returns the replies to `query`.
    local function replies(setup, query)
      clear()
      local chan = exec_lua(function()
        _G.input = {}
        return vim.api.nvim_open_term(0, {
          on_input = function(_, _, _, data)
            table.insert(_G.input, data)
          end,
        })
      end)
      api.nvim_chan_send(chan, setup .. '\027[5n')
      t.retry(nil, nil, function()
        t.eq('\027[0n', table.concat(exec_lua('return _G.input')))
      end)
      exec_lua('_G.input = {}')
      api.nvim_chan_send(chan, query .. '\027[5n')
      local got
      t.retry(nil, nil, function()
        got = table.concat(exec_lua('return _G.input'))
        t.eq('\027[0n', got:sub(-4))
      end)
      return got:sub(1, -5)
    end

    local unchanged = { 'out1', 'out2', 'abcdeZ', '' }

    it('ignores a sequence other than SGR with a colon in its parameters #749', function()
      for _, case in ipairs({
        { '\027[2:1J', unchanged },
        { '\027[2:J', unchanged },
        { '\027[22:J', unchanged },
        { '\027[2:1K', unchanged },
        { '\027[1:2H', unchanged },
        { '\027[1;2:1H', unchanged },
        { '\027[2:1A', unchanged },
        { '\027[:2C', unchanged },
        { '\027[2:1G', unchanged },
        { '\027[1:1L', unchanged },
        { '\027[1:1S', unchanged },
        { '\027[2:1b', unchanged },
        { '\027[4:1h', unchanged },
        -- Without a scroll region, the line feed moves the cursor down a row.
        { '\027[1:3r\027[3H\n', { 'out1', 'out2', 'abcdef', 'Z' } },
      }) do
        t.eq(case[2], lines_after(case[1]), vim.inspect(case[1]))
      end
      -- Neovim master acts on the private sequences that end in `m`: its parser exempts every
      -- final `m` from the colon check, not only SGR. modifyOtherKeys takes one sub-parameter, the
      -- modifier mask of its value (#775).
      t.eq('\027[>4;0m', replies('\027[>4:2m', '\027[?4m'))
      t.eq('\027[>4;0m', replies('\027[>4;2:1:1m', '\027[?4m'))
      t.eq('', replies('\027[>4;2m', '\027[?4:m'))
      t.eq('\027[?0u', replies('\027[>1:2u', '\027[?u'))
      t.eq('', replies('', '\027[4:1$p'))
      -- SGR keeps its sub-parameters.
      t.eq('\027P1$r0;4:3m\027\\', replies('\027[4:3m', '\027P$qm\027\\'))
    end)

    it('acts on the parameters a function takes and ignores the rest #749 #541', function()
      for _, case in ipairs({
        { '\027[2;1J', { '', '', '     Z', '' } },
        { '\027[2;;J', { '', '', '     Z', '' } },
        { '\027[2;1K', { 'out1', 'out2', '     Z', '' } },
        { '\027[1;2;1H', { 'oZt1', 'out2', 'abcdef', '' } },
        { '\027[2;1A', { 'out1 Z', 'out2', 'abcdef', '' } },
        { '\027[1;1B', { 'out1', 'out2', 'abcdef', '     Z' } },
        { '\027[2;1D', { 'out1', 'out2', 'abcZef', '' } },
        { '\027[1;1C', { 'out1', 'out2', 'abcdefZ', '' } },
        { '\027[2;1G', { 'out1', 'out2', 'aZcdef', '' } },
        { '\027[1;1d', { 'out1 Z', 'out2', 'abcdef', '' } },
        { '\027[2;1@', { 'out1', 'out2', 'abcdeZ f', '' } },
        { '\027[3G\027[2;1P', { 'out1', 'out2', 'abZf', '' } },
        { '\027[3G\027[2;1X', { 'out1', 'out2', 'abZ ef', '' } },
        { '\027[1;1L', { 'out1', 'out2', 'Z', 'abcdef' } },
        { '\027[1;1M', { 'out1', 'out2', 'Z', '' } },
        { '\027[1;1S', { 'out1', 'out2', 'abcdef', '     Z', '' } },
        { '\027[2;1b', { 'out1', 'out2', 'abcdeffZ', '' } },
        -- The scroll region is rows 1 to 3, whose top row goes into history.
        { '\027[1;3;1r\027[3H\n', { 'out1', 'out2', 'abcdef', 'Z', '' } },
      }) do
        t.eq(case[2], lines_after(case[1]), vim.inspect(case[1]))
      end
      -- The functions that Neovim master ports from libghostty-vt, which ignores these.
      t.eq('\027[4;2$y', replies('', '\027[4;1$p'))
      t.eq('\027[>4;2m', replies('\027[>4;2m', '\027[?4;1m'))
      t.eq('\027[>4;2m', replies('\027[>4;2;1m', '\027[?4m'))
      t.eq('\027[?1u', replies('\027[>1;2u', '\027[?u'))
      t.eq('\027[?1u', replies('\027[>1u\027[>2u\027[>3u\027[<2;1u', '\027[?u'))
    end)

    it('SM and RM set or reset each mode in their list #777', function()
      --- DECRQM's replies for IRM (4) and LNM (20) after `setup`: 1 is set, 2 reset.
      local function modes(setup)
        return replies(setup, '\027[4$p\027[20$p')
      end
      t.eq('\027[4;1$y\027[20;1$y', modes('\027[20;4h'))
      t.eq('\027[4;1$y\027[20;1$y', modes('\027[4;20h'))
      t.eq('\027[4;2$y\027[20;2$y', modes('\027[4h\027[20h\027[20;4l'))
      t.eq('\027[4;2$y\027[20;2$y', modes('\027[4h\027[20h\027[4;20l'))
      -- An empty parameter or an unknown mode doesn't stop the rest of the list.
      t.eq('\027[4;1$y\027[20;2$y', modes('\027[;99;4h'))
      -- Insert mode, set second, inserts `Z` before `f`.
      t.eq({ 'out1', 'out2', 'abcdeZf', '' }, lines_after('\027[20;4h'))
    end)

    it('ignores a sequence whose bytes are out of order up to its final byte #778', function()
      for _, seq in ipairs({
        '\027[1?2J',
        '\027[1<2H',
        '\027[1$2p',
        '\027[$?p',
        '\027[2$3x',
        '\027[1 ;2 q',
      }) do
        t.eq(unchanged, lines_after(seq), vim.inspect(seq))
      end
      -- A C0 control inside it is still executed: BS moves the cursor onto `e`.
      t.eq({ 'out1', 'out2', 'abcdZf', '' }, lines_after('\027[1?2\bJ'))
    end)

    --- Sets the pen to `start`, sends the SGR parameters `sgr`, and returns the DECRQSS reply that
    --- reports the pen.
    local function pen_after(start, sgr)
      return replies('\027[0;' .. start .. 'm\027[' .. sgr .. 'm', '\027P$qm\027\\')
    end

    it('SGR ignores a parameter with sub-parameters that no specification defines #779', function()
      for _, case in ipairs({
        { '0', '1:2;3', '0;3' },
        { '0', '3;1:2:5;9', '0;3;9' },
        { '0', '21:1', '0' },
        { '1;4', '22:1', '0;1;4' },
        { '1;4', '24:1', '0;1;4' },
        { '1;4', '0:1', '0;1;4' },
        { '1;4', ':1', '0;1;4' },
        { '1;4', ':', '0;1;4' },
        { '1;4', '4:3:1', '0;1;4' },
        -- An underline style that kitty doesn't define is a single underline.
        { '0', '4:9', '0;4' },
        { '0', '38:2:1:2:3', '0;38:2::1:2:3' },
      }) do
        t.eq('\027P1$r' .. case[3] .. 'm\027\\', pen_after(case[1], case[2]), vim.inspect(case))
      end
    end)

    it('SGR reads only the underline and color forms the specifications define #779', function()
      -- Neovim master, with libghostty-vt, reads `4:;3` as `4:0;3`; reads a sub-parameter left
      -- over from a color form as an attribute, so `38:5` sets blink and the `2` in `38:5:1:2`
      -- faint; and ignores `38:2::1:2:3:4`, whose last value is element 6, which xterm's reading
      -- of ISO 8613-6 ignores (MAINTAIN.md).
      t.eq('\027P1$r0;1;3;4m\027\\', pen_after('1;4', '4:;3'))
      t.eq('\027P1$r0m\027\\', pen_after('0', '38:5'))
      t.eq('\027P1$r0;1;4m\027\\', pen_after('1;4', '38:5:1:2'))
      t.eq('\027P1$r0;38:2::1:2:3m\027\\', pen_after('0', '38:2::1:2:3:4'))
    end)

    it('ignores a byte from 0xA0 to 0xFF inside a sequence #783', function()
      -- ED 1 erases up to the cursor; CUB 12; DECSED 2; DECRQM.
      local erased = { '', '', '     Z', '' }
      t.eq(erased, lines_after('\027[1\195\169J'))
      t.eq({ 'out1', 'out2', 'Zbcdef', '' }, lines_after('\027[1\195\1692D'))
      t.eq(erased, lines_after('\027[\195\169?2J'))
      t.eq('\027[4;2$y', replies('', '\027[4$\195\169p'))
      t.eq(unchanged, lines_after('\027[1?2\195\169J'))
    end)

    it('ignores a byte from 0x80 to 0x9F inside a sequence #783', function()
      -- With UTF-8 on, such a byte is part of a character, not a C1 control. Neovim master,
      -- with libghostty-vt, acts on it as a C1 control (MAINTAIN.md): the last bytes of `Ü`
      -- (9C, ST), `Ā` (80) and 0x85 (NEL) end the sequence, `Û` (9B) starts another one, and
      -- `Ð` (90, DCS) and U+1F61F (9F, APC) start a string, which drops `xy`.
      local erased = { '', '', '     Z', '' }
      t.eq(erased, lines_after('\027[1\195\156J'))
      t.eq(erased, lines_after('\027[1\196\128J'))
      t.eq({ 'out1', 'out2', 'Zbcdef', '' }, lines_after('\027[3\195\1552D'))
      t.eq({ 'out1', 'out2', 'abcdxyZ', '' }, lines_after('\027[1\195\144Dxy\027\\'))
      t.eq({ 'out1', 'out2', 'abcdxyZ', '' }, lines_after('\027[1\240\159\152\159Dxy\027\\'))
      t.eq('\027[4;2$y', replies('', '\027[4$\195\156p'))
      t.eq(unchanged, lines_after('\027[1?2\195\156J'))
      t.eq(unchanged, lines_after('\027[1?2\133J'))
    end)
  end)
end)

local t = require('test.testutil')
local n = require('test.functional.testnvim')()

local describe, it, before_each, pending = t.describe, t.it, t.before_each, t.pending
local clear, eval, eq = n.clear, n.eval, t.eq
local source = n.source

describe('vimscript', function()
  before_each(clear)

  if t.is_os('win') then
    it('uses the Windows user locale as a canonical fallback', function()
      clear({
        env = {
          LANG = '',
          LC_ALL = '',
          LC_CTYPE = '',
          LC_MESSAGES = '',
          LC_MONETARY = '',
          LC_TIME = '',
          LC_COLLATE = '',
        },
      })
      local lang = eval('v:lang')
      eq(true, lang:match('^[a-z][a-z]_') ~= nil)
      eq(lang, eval('v:ctype'))
      eq(lang, eval('v:lc_time'))
      eq(lang, eval('v:collate'))
      eq(lang:sub(1, 2), eval('&helplang'))
    end)

    it('initializes Windows locale categories from the environment', function()
      clear({
        env = {
          LANG = 'de_DE.UTF-8',
          LC_ALL = '',
          LC_CTYPE = '',
          LC_MESSAGES = '',
          LC_MONETARY = '',
          LC_TIME = '',
          LC_COLLATE = '',
        },
      })
      eq('de_DE.UTF-8', eval('v:lang'))
      eq('de_DE.UTF-8', eval('v:ctype'))
      eq('de_DE.UTF-8', eval('v:lc_time'))
      eq('de_DE.UTF-8', eval('v:collate'))
      eq('de', eval('&helplang'))
      eq('Juli', eval([[strftime('%B', 1594814400)]]))
    end)

    it('honors LC_ALL and per-category Windows locale overrides', function()
      clear({
        env = {
          LANG = 'de_DE.UTF-8',
          LC_ALL = 'C',
          LC_CTYPE = '',
          LC_MESSAGES = '',
          LC_MONETARY = '',
          LC_TIME = '',
          LC_COLLATE = '',
        },
      })
      eq('C', eval('v:lang'))
      eq('C', eval('v:ctype'))
      eq('C', eval('v:lc_time'))
      eq('C', eval('v:collate'))
      eq('', eval('&helplang'))
      eq({ 'A', 'B', 'b', 'e', 'ä' }, eval([[sort(['b', 'ä', 'e', 'A', 'B'], 'l')]]))

      clear({
        env = {
          LANG = 'en_US',
          LC_ALL = '',
          LC_CTYPE = '',
          LC_MESSAGES = '',
          LC_MONETARY = '',
          LC_TIME = 'de_DE.UTF-8',
          LC_COLLATE = 'C',
        },
      })
      eq('en_US', eval('v:lang'))
      eq('en_US', eval('v:ctype'))
      eq('de_DE.UTF-8', eval('v:lc_time'))
      eq('C', eval('v:collate'))
      eq('Juli', eval([[strftime('%B', 1594814400)]]))
      eq({ 'A', 'B', 'b', 'e', 'ä' }, eval([[sort(['b', 'ä', 'e', 'A', 'B'], 'l')]]))
    end)
  end

  it('parses `<SID>` with turkish locale', function()
    if not pcall(n.command, 'lang ctype tr_TR.UTF-8') then
      pending('Locale tr_TR.UTF-8 not supported')
      return
    end
    source([[
      let s:foo = 1
      func! <sid>_dummy_function()
        echo 1
      endfunc
      au VimEnter * call <sid>_dummy_function()
    ]])
    eq(nil, string.find(eval('v:errmsg'), '^E129'))
  end)

  it('str2float is not affected by locale', function()
    if not pcall(n.command, 'lang ctype sv_SE.UTF-8') then
      pending('Locale sv_SE.UTF-8 not supported')
      return
    end
    clear { env = { LANG = '', LC_NUMERIC = 'sv_SE.UTF-8' } }
    eq(2.2, eval('str2float("2.2")'))
  end)
end)

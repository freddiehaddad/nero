local t = require('test.testutil')
local n = require('test.functional.testnvim')()

local describe, it, before_each = t.describe, t.it, t.before_each
local eq = t.eq
local eval = n.eval
local api = n.api
local clear = n.clear

before_each(clear)

describe('extend()', function()
  it('succeeds to extend list with itself', function()
    api.nvim_set_var('l', { 1, {} })
    eq({ 1, {}, 1, {} }, eval('extend(l, l)'))
    eq({ 1, {}, 1, {} }, api.nvim_get_var('l'))

    api.nvim_set_var('l', { 1, {} })
    eq({ 1, {}, 1, {} }, eval('extend(l, l, 0)'))
    eq({ 1, {}, 1, {} }, api.nvim_get_var('l'))

    api.nvim_set_var('l', { 1, {} })
    eq({ 1, 1, {}, {} }, eval('extend(l, l, 1)'))
    eq({ 1, 1, {}, {} }, api.nvim_get_var('l'))
  end)
end)

describe('filter(), map(), mapnew() and foreach() on a Blob', function()
  -- Neovim calls the callback once more, for the index the Blob was cut
  -- down to, with the stale value of the removed byte there.
  it('stop at the end of a Blob that a callback shortened', function()
    n.exec([[
      func Shrink(i, v)
        call add(g:seen, [a:i, a:v])
        if a:i == 0
          unlockvar g:fb
          call remove(g:fb, 1, -1)
        endif
        return 1
      endfunc
    ]])
    for f, blobs in pairs({
      filter = { '0z00', '0z00' },
      map = { '0z01', '0z01' },
      mapnew = { '0z00', '0z01112233' },
      foreach = { '0z00', '0z00' },
    }) do
      n.exec(([[
        let g:fb = 0z00112233
        let g:seen = []
        let g:ret = %s(g:fb, function('Shrink'))
      ]]):format(f))
      eq({ { { 0, 0 } }, blobs[1], blobs[2] }, eval('[g:seen, string(g:fb), string(g:ret)]'), f)
    end
  end)
end)

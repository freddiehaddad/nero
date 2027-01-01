--- Generates runtime/doc/nero_diff.txt (|nero-differences|) from the
--- "Intentional differences from Neovim" table in MAINTAIN.md.
---
--- Each row becomes one list item made of its Nero cell. Rows whose Code
--- cell names a terminal source file go under "Terminal", the rest under
--- "Editor", in table order.
---
--- Usage: nvim -l src/gen/gen_nero_diff.lua [repo-root]

local root = _G.arg[1] or '.'
local MAINTAIN = root .. '/MAINTAIN.md'
local OUTPUT = root .. '/runtime/doc/nero_diff.txt'
local HEADING = '### 4. Intentional differences from Neovim'
local COLUMNS = { 'Nero', 'Neovim', 'Code', 'Regression test', 'Neovim report' }
local SOURCE_URL =
  'https://github.com/freddiehaddad/nero/blob/master/MAINTAIN.md#4-intentional-differences-from-neovim'
local WIDTH = 78

local function read_file(path)
  local f = assert(io.open(path, 'rb'))
  local text = f:read('*a')
  f:close()
  return (text:gsub('\r\n', '\n'))
end

--- Splits a GitHub Markdown table row into its cells. `\|` is a literal `|`,
--- also in code spans.
--- @param line string
--- @param lnum integer
--- @return string[]
local function split_row(line, lnum)
  assert(
    line:sub(1, 1) == '|' and line:sub(-1) == '|',
    ('MAINTAIN.md:%d: not a table row'):format(lnum)
  )
  local cells, cell = {}, {}
  local i = 2
  while i <= #line do
    local c = line:sub(i, i)
    if c == '\\' and line:sub(i + 1, i + 1) == '|' then
      cell[#cell + 1] = '|'
      i = i + 2
    elseif c == '|' then
      cells[#cells + 1] = vim.trim(table.concat(cell))
      cell = {}
      i = i + 1
    else
      cell[#cell + 1] = c
      i = i + 1
    end
  end
  return cells
end

--- @return {nero: string, code: string}[]
local function read_rows()
  local lines = vim.split(read_file(MAINTAIN), '\n', { plain = true })
  local start
  for i, line in ipairs(lines) do
    if line == HEADING then
      start = i
      break
    end
  end
  assert(start, 'MAINTAIN.md: heading not found: ' .. HEADING)

  local i = start + 1
  while lines[i] and lines[i]:sub(1, 1) ~= '|' do
    i = i + 1
  end
  assert(
    vim.deep_equal(split_row(lines[i], i), COLUMNS),
    ('MAINTAIN.md:%d: expected the columns %s'):format(i, table.concat(COLUMNS, ' | '))
  )
  assert(
    lines[i + 1]:match('^|[-|]+|$'),
    ('MAINTAIN.md:%d: expected the delimiter row'):format(i + 1)
  )

  local rows = {}
  i = i + 2
  while lines[i] and lines[i]:sub(1, 1) == '|' do
    local cells = split_row(lines[i], i)
    assert(
      #cells == #COLUMNS,
      ('MAINTAIN.md:%d: expected %d cells, got %d'):format(i, #COLUMNS, #cells)
    )
    assert(cells[1] ~= '', ('MAINTAIN.md:%d: empty Nero cell'):format(i))
    rows[#rows + 1] = { nero = cells[1], code = cells[3] }
    i = i + 1
  end
  assert(#rows > 0, 'MAINTAIN.md: the differences table has no rows')
  return rows
end

--- Converts Markdown links outside code spans to help text: a link to a Nero
--- issue becomes its URL, any other link its text followed by the URL.
--- @param text string
--- @return string
local function convert_links(text)
  local out = {}
  local i = 1
  while i <= #text do
    local c = text:sub(i, i)
    if c == '`' then
      local close = assert(text:find('`', i + 1, true), 'unclosed code span: ' .. text)
      out[#out + 1] = text:sub(i, close)
      i = close + 1
    else
      local s, e, label, url = text:find('^%[([^%]]*)%]%(([^)%s]+)%)', i)
      if s then
        out[#out + 1] = label:match('^#%d+$') and url or ('%s (%s)'):format(label, url)
        i = e + 1
      else
        out[#out + 1] = c
        i = i + 1
      end
    end
  end
  return table.concat(out)
end

--- Splits text into words at spaces outside code spans, so that a code span is
--- never broken across lines.
--- @param text string
--- @return string[]
local function words(text)
  local list, word, in_code = {}, {}, false
  for c in text:gmatch('.') do
    if c == '`' then
      in_code = not in_code
    end
    if c == ' ' and not in_code then
      if #word > 0 then
        list[#list + 1] = table.concat(word)
        word = {}
      end
    else
      word[#word + 1] = c
    end
  end
  if #word > 0 then
    list[#list + 1] = table.concat(word)
  end
  return list
end

--- A help line ending in ">" starts a code block, and one ending in "~" is a
--- heading.
local function bad_end(line)
  return line:match('[>~]$') ~= nil
end

--- Wraps one entry as a list item.
--- @param text string
--- @return string[]
local function list_item(text)
  local lines, line = {}, nil
  for _, word in ipairs(words(convert_links(text))) do
    if not line then
      line = '- ' .. word
    elseif vim.api.nvim_strwidth(line .. ' ' .. word) <= WIDTH then
      line = line .. ' ' .. word
    else
      -- Move the last word of a line that would end in ">" or "~" to the next.
      local head, last = line:match('^(.*%S) (%S+)$')
      if bad_end(line) and head and head ~= '-' then
        lines[#lines + 1] = head
        line = '  ' .. last .. ' ' .. word
      else
        lines[#lines + 1] = line
        line = '  ' .. word
      end
    end
  end
  lines[#lines + 1] = line
  for _, l in ipairs(lines) do
    assert(not bad_end(l), 'cannot wrap this entry without a line ending in ">" or "~": ' .. text)
  end
  return lines
end

--- @param code string
local function is_terminal(code)
  for file in code:gmatch('[%w_/.-]+%.rs') do
    if file:match('^vterm/') or file:match('^terminal[./]') then
      return true
    end
  end
  return false
end

local HEADER = [[
*nero_diff.txt*    Nero


                            NERO REFERENCE MANUAL


==============================================================================
Differences between Nero and Neovim                         *nero-differences*

Nero is a port of Neovim. Configurations, plugins and the Lua, Vimscript and
API interfaces work as they do in Neovim, and the rest of this manual applies
to Nero. This page lists each place where Nero deliberately behaves
differently from Neovim. Most of them fix a Neovim bug. The terminal emulator
of |terminal| buffers is Nero's own, and follows the terminal specifications.

Each entry describes what Nero does. How Neovim behaves instead, and the test
that checks each entry, are in the table this page is generated from:
]] .. SOURCE_URL .. [[


If Nero behaves differently from Neovim in a way this page doesn't list,
please report it: https://github.com/freddiehaddad/nero/issues

See |vim-differences| for how Neovim, and so Nero, differs from Vim.

                                      Type |gO| to see the table of contents.
]]

local function section(title, tag, items)
  local out = {
    '',
    ('='):rep(WIDTH),
    title .. (' '):rep(WIDTH - #title - #tag) .. tag,
  }
  for _, item in ipairs(items) do
    out[#out + 1] = ''
    vim.list_extend(out, list_item(item))
  end
  return out
end

local editor, terminal = {}, {}
for _, row in ipairs(read_rows()) do
  table.insert(is_terminal(row.code) and terminal or editor, row.nero)
end

local out = vim.split(HEADER, '\n', { plain = true })
table.remove(out) -- The HEADER ends with a newline.
vim.list_extend(out, section('Editor', '*nero-differences-editor*', editor))
vim.list_extend(out, section('Terminal', '*nero-differences-terminal*', terminal))
vim.list_extend(out, { '', ' vim:tw=78:ts=8:et:ft=help:norl:', '' })

local f = assert(io.open(OUTPUT, 'wb'))
f:write(table.concat(out, '\n'))
f:close()
print(('Rendering %s (%d entries)'):format('runtime/doc/nero_diff.txt', #editor + #terminal))

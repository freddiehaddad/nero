local version, suffix = assert(vim.env.PACKAGE_VERSION):match('^(%d+%.%d+%.%d+)(.*)$')
assert(version)
local api_prerelease = ({ ['true'] = true, ['false'] = false })[vim.env.API_PRERELEASE]
assert(api_prerelease ~= nil, 'API_PRERELEASE must be true or false')
assert(suffix ~= '' or not api_prerelease, 'a stable release cannot have a prerelease API')
local major, minor, patch = version:match('^(%d+)%.(%d+)%.(%d+)$')
local plugin = vim.version()
assert(
  plugin.major == tonumber(major)
    and plugin.minor == tonumber(minor)
    and plugin.patch == tonumber(patch)
)
assert((plugin.prerelease ~= nil) == (suffix ~= ''))
assert(vim.fn.has('nvim-' .. version) == 1)
assert(vim.fn.has(('nvim-%s.%s.%d'):format(major, minor, tonumber(patch) + 1)) == 0)
assert(jit.arch == vim.env.PACKAGE_ARCH, 'unexpected binary architecture: ' .. jit.arch)

local result = vim.system({ vim.v.progpath, '--api-info' }):wait()
assert(result.code == 0)
local api = vim.mpack.decode(result.stdout).version
assert(api.major == plugin.major and api.minor == plugin.minor and api.patch == plugin.patch)
assert(api.prerelease == (suffix ~= '') and api.api_prerelease == api_prerelease)
assert(api.api_level == tonumber(vim.env.API_LEVEL) and api.api_compatible == 0)
local expected = assert(vim.uv.fs_realpath(vim.env.PACKAGE_RUNTIME))
assert(vim.uv.fs_realpath(vim.env.VIMRUNTIME) == expected, 'not using the packaged runtime')
vim.cmd.help('news')
assert(
  vim.uv.fs_realpath(vim.api.nvim_buf_get_name(0))
    == vim.uv.fs_realpath(expected .. '/doc/news.txt')
)
-- :help news describes this release: "in Nero X.Y" while X.Y is developed, or
-- "since Nero X.(Y-1)" on a release branch, as Neovim's news does.
local heading = ''
for _, line in ipairs(vim.api.nvim_buf_get_lines(0, 0, -1, false)) do
  if line:find('%*news%*$') then
    heading = line
    break
  end
end
local word, news_major, news_minor = heading:match('^Notable changes (%a+) Nero (%d+)%.(%d+)%s')
assert(
  news_major == major
    and (
      (word == 'in' and tonumber(news_minor) == tonumber(minor))
      or (word == 'since' and tonumber(news_minor) == tonumber(minor) - 1)
    ),
  ('news.txt heading does not describe Nero %s.%s: %s'):format(major, minor, heading)
)
assert(vim.treesitter.language.add('lua'))

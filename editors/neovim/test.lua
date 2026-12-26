-- Starts the language server in a real Neovim, set up as `editors/README.md` says, and
-- checks what an editor shows:
--
--   nvim --headless --clean -u editors/neovim/test.lua
--
-- `SUPER_BIN` names the program to test; without it, `super` on the PATH. A C compiler, `cc`,
-- builds the Tree-sitter parser for the colours; without one, that part is left out.
local here = vim.fs.dirname(vim.fs.abspath(debug.getinfo(1, "S").source:sub(2)))

local function fail(message)
  io.stderr:write("FAILED: " .. message .. "\n")
  vim.cmd("cquit 1")
end

local function check(name, ok, found)
  if not ok then
    fail(name .. (found and (", found " .. vim.inspect(found)) or ""))
  end
  io.stdout:write("ok   " .. name .. "\n")
end

-- The configuration is the one that the README gives, word for word.
local readme = table.concat(vim.fn.readfile(here .. "/../README.md"), "\n")
local config = readme:match("### Neovim.-```lua\n(.-)```")
if not config then
  fail("editors/README.md has no configuration for Neovim")
end
if vim.env.SUPER_BIN then
  config = config:gsub('cmd = { "super"', function()
    return "cmd = { " .. vim.inspect(vim.env.SUPER_BIN)
  end)
end

-- The Tree-sitter grammar and its query, as Neovim applies them. Of several captures the last counts.
local function colours()
  if vim.fn.executable("cc") == 0 then
    io.stdout:write("skip the colours: there is no `cc`\n")
    return
  end
  local grammar = here .. "/../tree-sitter-super"
  local dir = vim.fn.tempname()
  vim.fn.mkdir(dir .. "/parser", "p")
  vim.fn.mkdir(dir .. "/queries/super", "p")
  local built = vim.system({
    "cc", "-shared", "-fPIC", "-O1", "-I" .. grammar .. "/src", "-o", dir .. "/parser/super.so",
    grammar .. "/src/parser.c", grammar .. "/src/scanner.c",
  }, { text = true }):wait()
  check("the parser compiles", built.code == 0, built.stderr)
  assert(vim.uv.fs_copyfile(grammar .. "/queries/highlights.scm", dir .. "/queries/super/highlights.scm"))
  vim.opt.runtimepath:prepend(dir)

  vim.cmd.enew()
  vim.api.nvim_buf_set_lines(0, 0, -1, false, {
    "Month = i64 where 1 <= it && it <= 12",
    "Late = dates.Month where it > LIMIT",
    "f(where: str) { print(where) }",
    "g() {",
    "    size = f",
    "    where = 2",
    "}",
    "User: Loud = extend {",
    "    Item: type = i64",
    "}",
  })
  vim.treesitter.start(0, "super")
  check("the parser reads it all", not vim.treesitter.get_parser(0):parse(true)[1]:root():has_error())
  for _, case in ipairs({
    { 0, 0, "type" },
    { 0, 8, "type.builtin" },
    { 0, 12, "keyword" },
    { 1, 13, "type" },
    { 1, 19, "keyword" },
    { 1, 30, "constant" },
    { 2, 2, "property" },
    { 2, 22, "variable" },
    { 5, 4, "variable" },
    { 7, 6, "type" },
    { 7, 13, "keyword" },
    { 8, 10, "type" },
  }) do
    local captures = vim.treesitter.get_captures_at_pos(0, case[1], case[2])
    local last = captures[#captures] and captures[#captures].capture
    check(("%d:%d is a %s"):format(case[1] + 1, case[2] + 1, case[3]), last == case[3], last)
  end
  vim.cmd("bwipeout!")
end

local function main()
  assert(loadstring(config))()
  local dir = vim.fn.tempname()
  vim.fn.mkdir(dir, "p")
  vim.fn.writefile({ '[pod]', 'name = "editor"', 'version = "0.1.0"' }, dir .. "/Pod.toml")
  vim.fn.writefile({
    "/// Twice the number.",
    "twice(n: i64) : i64 => n * 2",
    "",
    "main() {",
    "    size = twice(21)",
    '    print("{size}")',
    "}",
  }, dir .. "/main.sr")
  vim.cmd.edit(dir .. "/main.sr")
  check("the file type is known", vim.bo.filetype == "super", vim.bo.filetype)

  local attached = vim.wait(20000, function()
    return #vim.lsp.get_clients({ bufnr = 0, name = "super" }) == 1
  end, 50)
  check("the server starts", attached)
  local client = vim.lsp.get_clients({ bufnr = 0, name = "super" })[1]

  local function ask(method, line, column, more)
    local params = vim.tbl_extend("force", {
      textDocument = vim.lsp.util.make_text_document_params(0),
      position = { line = line, character = column },
    }, more or {})
    local answer = client:request_sync(method, params, 20000, 0)
    if not answer or answer.err then
      fail(method .. ": " .. vim.inspect(answer))
    end
    return answer.result
  end

  local hover = vim.inspect(ask("textDocument/hover", 4, 12))
  check("hover shows the declaration", hover:find("twice%(n: i64%)") ~= nil, hover)
  check("hover shows the comment", hover:find("Twice the number") ~= nil, hover)

  local place = ask("textDocument/definition", 4, 12)
  place = place[1] or place
  local line = (place.range or place.targetSelectionRange).start.line
  check("definition finds the function", line == 1, place)

  local names = ask("textDocument/completion", 5, 12)
  local labels = vim.tbl_map(function(item) return item.label end, names.items or names)
  check("completion offers the variable", vim.tbl_contains(labels, "size"), labels)

  local edit = ask("textDocument/rename", 4, 5, { newName = "total" })
  vim.lsp.util.apply_workspace_edit(edit, client.offset_encoding)
  local text = table.concat(vim.api.nvim_buf_get_lines(0, 0, -1, false), "\n")
  check("rename reaches the hole of a text", text:find("{total}", 1, true) ~= nil, text)

  vim.api.nvim_buf_set_lines(0, 4, 5, false, { "    total = twice(\"no\")  " })
  local found
  vim.wait(20000, function()
    found = vim.diagnostic.get(0)
    return #found > 0
  end, 50)
  check("a mistake is marked at its line", found[1] and found[1].lnum == 4, found)
  check("the mark has its code", tostring(found[1].code):find("E0201") ~= nil, found[1])

  vim.api.nvim_buf_set_lines(0, 4, 5, false, { "  total = twice(21)  " })
  local gone = vim.wait(20000, function()
    return #vim.diagnostic.get(0, { severity = vim.diagnostic.severity.ERROR }) == 0
  end, 50)
  check("the mark goes away with the mistake", gone, vim.diagnostic.get(0))
  vim.lsp.buf.format({ timeout_ms = 20000 })
  line = vim.api.nvim_buf_get_lines(0, 4, 5, false)[1]
  check("format gives the line its place", line == "    total = twice(21)", line)

  vim.api.nvim_buf_set_lines(0, 0, -1, false, {
    "Month = i64 where 1 <= it && it <= 12",
    "",
    "main() {",
    "    month: Month = 13",
    "    where = 2",
    "    print(month + where)",
    "}",
  })
  vim.wait(20000, function()
    found = vim.diagnostic.get(0, { severity = vim.diagnostic.severity.ERROR })
    return #found > 0
  end, 50)
  check("a value outside of the condition of its type is marked", #found == 1 and found[1].lnum == 3, found)

  client:stop()
  check("the server ends", vim.wait(10000, function() return client:is_stopped() end, 50))
  colours()
  vim.cmd("qall!")
end

vim.api.nvim_create_autocmd("VimEnter", {
  callback = function()
    vim.schedule(function()
      local ok, err = xpcall(main, debug.traceback)
      if not ok then fail(err) end
    end)
  end,
})

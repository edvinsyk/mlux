-- nvim --headless -u NONE -l tests/editor_client.lua
-- Only the transport is stubbed. Drive the real plugin, buffers and timers.
local api = vim.api
local frames, closed, on_data = {}, {}, {}
local id = 0
vim.fn.sockconnect = function(mode, path, opts)
  assert(mode == "pipe" and path == "/test/socket")
  id = id + 1
  on_data[id] = opts.on_data
  return id
end
vim.fn.chansend = function(channel, frame)
  assert(not closed[channel] and frame:sub(-1) == "\n")
  local msg = vim.json.decode(frame)
  msg.channel = channel
  table.insert(frames, msg)
  return #frame
end
vim.fn.chanclose = function(channel) closed[channel] = true end
dofile("editors/nvim/plugin/mlux.lua")

local function edit(text)
  api.nvim_buf_set_lines(0, 0, -1, false, {text, "second"})
  vim.cmd("doautocmd TextChangedI")
end

local function move(line)
  api.nvim_win_set_cursor(0, {line, 0})
  vim.cmd("doautocmd CursorMoved")
end

edit("å")
vim.cmd("MluxAttach /test/socket")
assert(#frames == 1 and frames[1].text == "å\nsecond\n")
move(2)
assert(vim.wait(500, function() return #frames == 2 end, 5))
assert(frames[2].op == "cursor" and frames[2].line == 2 and frames[2].text == nil)

edit("updated")
for i = 1, 8 do
  move(i % 2 + 1)
  vim.wait(40)
end
assert(#frames >= 3 and frames[3].op == "update" and frames[3].text == "updated\nsecond\n")
local before = #frames
for i = 1, 16 do
  edit("draft " .. i)
  vim.wait(45)
end
assert(#frames > before, "continuous typing starved the preview")
assert(vim.wait(500, function() return frames[#frames].text == "draft 16\nsecond\n" end, 5))

edit("stop before timer")
before = #frames
vim.cmd.MluxStop()
vim.wait(200)
assert(#frames == before and closed[1], "detach sent quit or a delayed snapshot")
vim.cmd("MluxAttach /test/socket")
assert(frames[#frames].channel == 2 and frames[#frames].text == "stop before timer\nsecond\n")
on_data[1](1, {""})
vim.wait(20)
assert(not closed[2], "late EOF closed the new session")
on_data[2](2, {""})
assert(vim.wait(500, function() return closed[2] end, 5))
print("Neovim editor synchronization passed")

-- Neovim 0.10+. No dependencies beyond mlux and (for :MluxRex) Rex.
if vim.g.loaded_mlux_sync then return end
vim.g.loaded_mlux_sync = true

local api, uv = vim.api, vim.uv
local sessions = {}
local cursor_ms, edit_ms, max_edit_ms = 20, 140, 500

local function stop(s)
  if sessions[s.buf] ~= s then return end
  sessions[s.buf] = nil
  api.nvim_del_augroup_by_id(s.group)
  s.timer:stop()
  s.timer:close()
  if s.channel then
    if s.dir then pcall(vim.fn.chansend, s.channel, '{"op":"quit"}\n') end
    pcall(vim.fn.chanclose, s.channel)
  end
  if s.dir then
    -- mlux owns and unlinks the socket. Remove only an empty directory.
    local function cleanup(n)
      if not uv.fs_rmdir(s.dir) and n > 0 then
        vim.defer_fn(function() cleanup(n - 1) end, 100)
      end
    end
    cleanup(50)
  end
end

local function sync(s)
  if sessions[s.buf] ~= s or not s.channel then return end
  s.pending_tick, s.dirty_since = nil, nil
  local tick = api.nvim_buf_get_changedtick(s.buf)
  local msg = { op = "cursor", line = s.line }
  if s.tick ~= tick then
    msg.op = "update"
    msg.text = table.concat(api.nvim_buf_get_lines(s.buf, 0, -1, false), "\n")
    if vim.bo[s.buf].endofline then msg.text = msg.text .. "\n" end
  elseif s.sent == s.line then
    return
  end
  local frame = vim.json.encode(msg) .. "\n"
  if #frame > 8 * 1024 * 1024 then
    stop(s)
    vim.notify("mlux snapshot exceeds 8 MiB", vim.log.levels.ERROR)
    return
  end
  local ok, n = pcall(vim.fn.chansend, s.channel, frame)
  if not ok or n == 0 then
    stop(s)
    return
  end
  s.tick, s.sent = tick, s.line
end

-- Cursor movement must never restart an edit timer. Bound the debounce
-- during sustained typing, and always sample the latest cursor at send time.
local function schedule(s)
  if api.nvim_get_current_buf() == s.buf then s.line = api.nvim_win_get_cursor(0)[1] end
  if not s.channel then return end -- connect() sends a complete snapshot
  local tick = api.nvim_buf_get_changedtick(s.buf)
  local delay = cursor_ms
  if tick ~= s.tick then
    if tick == s.pending_tick then return end
    s.pending_tick = tick
    local now = uv.now()
    s.dirty_since = s.dirty_since or now
    delay = math.min(edit_ms, math.max(0, max_edit_ms - (now - s.dirty_since)))
  elseif s.timer:is_active() or s.line == s.sent then
    return
  end
  s.timer:start(delay, 0, vim.schedule_wrap(function() sync(s) end))
end

local function connect(s, retries)
  if sessions[s.buf] ~= s then return end
  if retries > 0 and not uv.fs_stat(s.path) then
    vim.defer_fn(function() connect(s, retries - 1) end, 100)
    return
  end
  local ok, ch = pcall(vim.fn.sockconnect, "pipe", s.path, {
    on_data = function(id, data)
      if #data == 1 and data[1] == "" then
        vim.schedule(function() if s.channel == id then stop(s) end end)
      end
    end,
  })
  if ok and ch > 0 then
    s.channel = ch
    sync(s)
  elseif retries > 0 then
    vim.defer_fn(function() connect(s, retries - 1) end, 100)
  else
    stop(s)
    vim.notify("Cannot connect to mlux at " .. s.path, vim.log.levels.ERROR)
  end
end

local function start(path)
  local buf = api.nvim_get_current_buf()
  if sessions[buf] then return vim.notify("Use :MluxStop first") end
  local s = { buf = buf, path = path, line = api.nvim_win_get_cursor(0)[1] }
  local argv
  if not path then
    if not vim.env.REX_BLOCK then return vim.notify("Run :MluxRex inside Rex") end
    s.dir = assert(uv.fs_mkdtemp("/tmp/mlux-XXXXXX"))
    s.path = s.dir .. "/viewer.sock"
    local file = api.nvim_buf_get_name(buf)
    if file == "" then file = vim.fn.getcwd() .. "/untitled.md" end
    argv = { vim.env.REX_BIN or "rex", "split", "-b", vim.env.REX_BLOCK,
      "--split=right", "-c", vim.fn.getcwd(), "--label", "mlux", "--",
      vim.fn.exepath("mlux") ~= "" and vim.fn.exepath("mlux") or "mlux", "--socket", s.path, "--wait-for-editor", file }
  end
  sessions[buf] = s
  s.group = api.nvim_create_augroup("mlux_" .. buf, {})
  s.timer = assert(uv.new_timer())
  api.nvim_create_autocmd({ "CursorMoved", "CursorMovedI", "TextChanged", "TextChangedI",
    "TextChangedP", "InsertLeave", "BufEnter", "BufWritePost" }, {
    buffer = buf, group = s.group,
    callback = function() schedule(s) end,
  })
  api.nvim_create_autocmd("BufUnload", {
    group = s.group, buffer = buf, callback = function() stop(s) end,
  })
  api.nvim_create_autocmd("VimLeavePre", {
    group = s.group, callback = function() stop(s) end,
  })
  if argv then
    local ok, job = pcall(vim.fn.jobstart, argv, {
      on_exit = function(_, code)
        if code ~= 0 and sessions[buf] == s then
          stop(s)
          vim.notify("Rex split failed (exit " .. code .. ")", vim.log.levels.ERROR)
        end
      end,
    })
    if not ok or job <= 0 then
      stop(s)
      return vim.notify("Cannot launch Rex", vim.log.levels.ERROR)
    end
  end
  connect(s, argv and 100 or 0)
end

api.nvim_create_user_command("MluxAttach", function(opts) start(opts.fargs[1]) end,
  { nargs = 1, complete = "file" })
api.nvim_create_user_command("MluxRex", function() start() end, {})
api.nvim_create_user_command("MluxStop", function()
  local s = sessions[api.nvim_get_current_buf()]
  if s then stop(s) end
end, {})

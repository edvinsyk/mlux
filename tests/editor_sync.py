"""Run after cargo build with nvim on PATH. Simulate Rex's PTY, not its graphics."""
import fcntl
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time


def split(args):
    cwd = os.getcwd()
    assert args[:8] == ["split", "-b", "block:123", "--split=right", "-c",
                        cwd, "--label", "mlux"], args
    assert args[8:11] == ["--", str(Path(cwd, "target/debug/mlux").resolve()), "--socket"]
    assert args[12:] == ["--wait-for-editor", os.environ["DOC"]]
    pid, fd = pty.fork()
    if pid == 0:
        fcntl.ioctl(1, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 800, 480))
        os.execv(args[9], [args[9], "--debug", "--log", os.environ["LOG"], *args[10:]])
    deadline = time.monotonic() + 40
    output = bytearray()
    while time.monotonic() < deadline:
        if select.select([fd], [], [], 0.1)[0]:
            try:
                chunk = os.read(fd, 65536)
            except OSError:
                break
            if not chunk:
                break
            output.extend(chunk)
    else:
        os.kill(pid, 9)
    assert os.waitpid(pid, 0)[1] == 0, output[-500:]
    assert b"\x1b_G" in output
    assert not Path(args[11]).exists()
    Path(os.environ["DONE"]).touch()


LUA = r"""
local function log()
  if vim.fn.filereadable(vim.env.LOG) == 0 then return "" end
  return table.concat(vim.fn.readfile(vim.env.LOG), "\n")
end
local function wait_for(pattern)
  assert(vim.wait(15000, function() return log():match(pattern) end, 50), pattern)
end
vim.cmd.edit(vim.fn.fnameescape(vim.env.DOC))
local lines = {}
for i=1,80 do vim.list_extend(lines, {"# Heading å " .. i, ""}) end
vim.api.nvim_buf_set_lines(0, 0, -1, false, lines)
vim.cmd.MluxRex()
wait_for("fork build complete")
vim.api.nvim_win_set_cursor(0, {101, 0})
vim.cmd("doautocmd CursorMoved")
wait_for("editor line 101 %-> y=[1-9]")
assert(select(2,log():gsub("building tiled document","")) == 1)
vim.api.nvim_buf_set_lines(0, 0, 1, false, {"# Changed while unsaved"})
vim.cmd("doautocmd TextChangedI")
wait_for("fork build complete.-incremental Typst rebuild complete")
vim.cmd.MluxStop()
assert(vim.wait(5000, function() return vim.fn.filereadable(vim.env.DONE) == 1 end))
"""


def test():
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        rex = folder / "rex"
        rex.write_text("#!/bin/sh\nexec python3 \"$SCRIPT\" \"$@\" 2>\"$LOG.err\"\n")
        rex.chmod(0o700)
        doc = folder / "draft file.md"
        script = folder / "test.lua"
        script.write_text(LUA)
        log = folder / "viewer.log"
        env = dict(os.environ, RUST_LOG="debug", REX_BIN=str(rex), REX_BLOCK="block:123",
                   DOC=str(doc), LOG=str(log), DONE=str(folder / "done"),
                   SCRIPT=str(Path(__file__).resolve()),
                   PATH=str(Path("target/debug").resolve()) + ":" + os.environ["PATH"])
        try:
            subprocess.run(["nvim", "--headless", "-u", "NONE",
                            "-c", "source editors/nvim/plugin/mlux.lua",
                            "-l", str(script)], env=env, timeout=60, check=True)
        except Exception:
            if (folder / "viewer.log.err").exists():
                print((folder / "viewer.log.err").read_text())
            if log.exists():
                print(log.read_text()[-2000:])
            raise
        assert not doc.exists()


if __name__ == "__main__":
    if len(sys.argv) > 1:
        split(sys.argv[1:])
    else:
        test()

# Editor synchronization

## Install the fork

Use Rust 1.91 or later, Neovim 0.10 or later, and a terminal that supports
mlux's Kitty graphics and reports pixel dimensions. Run the following in a
directory where you keep source checkouts.

```sh
git clone --branch editor-sync https://github.com/edvinsyk/mlux.git
cd mlux
cargo install --locked --path .
mkdir -p ~/.config/nvim/plugin
cp editors/nvim/plugin/mlux.lua ~/.config/nvim/plugin/
mlux --help
```

Look for `--socket` and `--wait-for-editor`. When upgrading, update both the
binary and the Lua plugin. Put Cargo's bin directory on PATH in both the editor
and the preview environment. If you use NVIM_APPNAME, copy the Lua file to
the plugin directory under `:echo stdpath('config')` instead. Alternatively,
add the absolute path of `editors/nvim` to your runtimepath in init.lua.

## Neovim inside Rex

Restart Neovim, open a Markdown buffer, and run **:MluxRex**. The plugin
uses REX_BLOCK and runs `rex split -b <block> --split=right` in the same
tab. Set REX_BIN to the Rex CLI path if it isn't on PATH. The viewer must
run on the same host as Neovim, with access to the same filesystem.
No session is created or renamed. The plugin passes `--wait-for-editor`, so
the first Typst build uses the current buffer, even if an older file with
the same name exists on disk.

Move down a long document, type a heading without saving, then resize the
pane. The heading should remain visible. **:MluxStop** detaches the current
buffer and asks a plugin-launched viewer to quit. Press **q** in the viewer
to exit directly. Each preview follows one buffer. Stop and restart it
after renaming the file. Unnamed buffers use the working directory for
relative images. Markdown is passed to mlux as written, including in .qmd
files. This does not execute code chunks or invoke Quarto.

## Manual launch and other editors

In an adjacent terminal, make a private directory and start the viewer.
For fish, use `set dir (mktemp -d /tmp/mlux.XXXXXX)` for the first line.

```sh
dir=$(mktemp -d /tmp/mlux.XXXXXX)
echo "$dir/viewer.sock"
mlux --socket "$dir/viewer.sock" ./draft.md
rmdir "$dir"
```

In Neovim, run `:MluxAttach /tmp/mlux.XXXXXX/viewer.sock` with the printed
path. This sends the whole current buffer immediately. Only attach to a
trusted viewer since it receives unsaved text. Stopping a manual attachment
leaves the viewer open with the last snapshot.

The viewer accepts one active Unix stream connection at a time. Send UTF-8
JSON objects, one per LF-terminated line, with no handshake or replies.
Use positive, one-based source lines. For example, from Python:

```python
import json
import socket
import sys

with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
    client.connect(sys.argv[1])
    def send(**message):
        client.sendall((json.dumps(message, ensure_ascii=False) + "\n").encode())
    send(op="update", text="# Draft\n\nUnsaved text\n", line=1)
    send(op="cursor", line=3)
    # send(op="quit")  # close the viewer
```

- `update` replaces the entire in-memory document and moves to the specified
  line. Empty text is valid. The file path supplies the initial content
  and resource directory by default. A missing file starts empty. Add
  `--wait-for-editor` to skip reading the source file and wait up to 15 seconds
  for an initial `update`. A cursor alone cannot start that first build.
  The file path still supplies the resource directory. No saves are needed.
- `cursor` changes the viewport without calling Typst. The viewer indexes
  the existing Markdown offsets on rendered lines, falling back to block
  starts. Wrapped lines use their first baseline. Unmapped lines follow
  the preceding mapped line or the top. Targets sit about a third of the
  way down the pane, clamped to document bounds.
- `quit` closes the viewer. Disconnecting alone preserves the last snapshot
  and allows another editor to attach. After reconnecting, send a full update.
- Each frame is limited to 8 MiB including the newline. Oversized frames
  disconnect the sender. Malformed messages are ignored. Incomplete frames
  are discarded on disconnect. Keep socket paths short and use a fresh,
  owned directory with mode 0700. Existing paths are never overwritten.
- Socket mode is exclusive with stdin, file watching and PNG export.
  Local document navigation is pinned to the original path. Reload and
  resize retain the current buffer. Start a regular viewer for disk watching.

## How updates reach the viewer

Neovim batches cursor movements over 20 ms. It sends a snapshot after
140 ms without an edit, or after 500 ms of continuous typing. Moving the
cursor updates the line included in that snapshot without delaying it.

The viewer stays single-threaded so that it can fork the Typst renderer.

- `src/viewer/editor/transport.rs` owns the Unix listener, client and JSON
  framing. Each read has a byte and iteration budget.
- `src/viewer/editor.rs` keeps the latest pending snapshot and cursor
  together. It handles duplicate snapshots as cursor moves and indexes
  the rendered lines once per build.
- `src/viewer/mod.rs` owns the active Markdown. While waiting for renderer
  metadata it collects edits and handles quit requests. It lets the current
  build finish before applying the latest pending edit, so repeated edits
  cannot continually restart a slow build. A changed snapshot uses the
  existing double-buffered reload and tile cache.

## Incremental Typst compilation

This is automatic for editor snapshots and `--watch` changes. Cursor moves
still skip compilation entirely. No protocol or plugin changes are needed.

For a text edit, mlux keeps the same renderer process. It runs the usual
isolated Markdown prescan and drains outstanding tile and highlight replies
before sending the next revision. The renderer reloads local assets and
regenerates Markdown mappings. It updates the content and sidebar sources
with Typst's `Source::replace`, which reparses around the changed range.
Typst can reuse memoized work across calls to `compile`. Each edit ages
the cache and evicts entries unused for three revisions.

The Markdown conversion, source mapping and tile hashing still process
the whole document. Changes that alter line wrapping or document-wide
styles can also require extensive layout work. Timings depend on the edit.

Resize, zoom, local link navigation and an explicit `:reload` start fresh.
With `--allow-remote-images`, every build follows the original path so URL
fetching stays in the parent. If an incremental request or build fails,
mlux retries the current source once in a new renderer. Use `--log FILE`
and look for `incremental Typst rebuild complete` to verify reuse.

### Benchmark

Run from the checkout with the same profile when comparing results.

```sh
env MLUX_BENCH_REBUILD=1 cargo test --locked --release --test test_renderer
```

The benchmark changes one digit in the middle of a 100-section document
and compares tile hashes with a fresh renderer after each edit. It reports
median time over eight edits after warmup, from the parent request through
metadata receipt. It includes the prescan, IPC, layout and tile hashing.
Font discovery, rasterization, terminal transfer and editor delays are
outside the measurement. Omit `--release` for a debug build.

## Verification

Run `cargo test --locked` for the Rust suite. Run
`nvim --headless -u NONE -l tests/editor_client.lua` to test Neovim's
scheduling and session lifecycle with a stubbed transport.

Run `cargo build --locked`
then `python3 tests/editor_sync.py` from the repository root with Neovim
on PATH. The smoke test substitutes a Rex command that checks arguments
and opens a pseudo-terminal. It exercises the real socket, Neovim, Typst
and graphics command output. It requires local Unix socket permissions.
For visual verification, use the Rex steps above and compare a saved
document with the same file opened directly in mlux.

//! One local editor per preview. Keep all I/O nonblocking and single-threaded:
//! the viewer forks a fresh sandboxed renderer on every rebuild.
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::num::NonZeroUsize;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

use crate::frame::VisualLine;
use serde::Deserialize;

const MAX_FRAME: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Cursor { line: NonZeroUsize },
    Update { line: NonZeroUsize, text: String },
    Quit,
}

#[derive(Default)]
pub(super) struct Batch {
    pub line: Option<usize>,
    pub text: Option<String>,
    pub quit: bool,
}

pub(super) struct Editor {
    listener: UnixListener,
    identity: (u64, u64),
    client: Option<Client>,
    pub line: Option<usize>,
}

impl Editor {
    pub fn bind(path: &Path) -> anyhow::Result<Self> {
        let parent = fs::metadata(path.parent().unwrap_or(Path::new("")))?;
        // SAFETY: geteuid has no preconditions.
        anyhow::ensure!(
            parent.uid() == unsafe { libc::geteuid() } && parent.mode() & 0o077 == 0,
            "use an owned private directory (mode 0700) for --socket"
        );
        let listener = UnixListener::bind(path)?;
        let meta = fs::symlink_metadata(path)?;
        let editor = Self {
            listener,
            identity: (meta.dev(), meta.ino()),
            client: None,
            line: None,
        };
        editor.listener.set_nonblocking(true)?;
        Ok(editor)
    }

    pub fn poll(&mut self) -> io::Result<Batch> {
        if self.client.is_none() {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(true)?;
                    self.client = Some(Client::new(stream));
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(Batch::default()),
                Err(e) => return Err(e),
            }
        }
        let client = self.client.as_mut().unwrap();
        let batch = client.read_batch();
        if client.closed {
            self.client = None;
        }
        self.line = batch.line.or(self.line);
        Ok(batch)
    }
}

struct Client {
    reader: BufReader<UnixStream>,
    frame: Vec<u8>,
    closed: bool,
}

impl Client {
    fn new(stream: UnixStream) -> Self {
        Self {
            reader: BufReader::new(stream),
            frame: Vec::new(),
            closed: false,
        }
    }

    fn read_batch(&mut self) -> Batch {
        let mut batch = Batch::default();
        // Limit work even if a producer writes continuously. A cursor following
        // an update supersedes its line, never its pending text.
        let reader = &mut self.reader;
        let mut budget = 1024 * 1024;
        for _ in 0..1024 {
            let bytes = match reader.fill_buf() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Ok([]) | Err(_) => {
                    self.closed = true;
                    break;
                }
                Ok(bytes) => bytes,
            };
            let n = bytes
                .iter()
                .position(|b| *b == b'\n')
                .map_or(bytes.len(), |i| i + 1);
            if self.frame.len() + n > MAX_FRAME {
                self.closed = true;
                break;
            }
            self.frame.extend_from_slice(&bytes[..n]);
            reader.consume(n);
            if self.frame.ends_with(b"\n") {
                match serde_json::from_slice(&self.frame) {
                    Ok(Request::Cursor { line }) => batch.line = Some(line.get()),
                    Ok(Request::Update { line, text }) => {
                        batch.line = Some(line.get());
                        batch.text = Some(text);
                    }
                    Ok(Request::Quit) => batch.quit = true,
                    Err(_) => log::warn!("invalid editor message"),
                }
                self.frame.clear();
            }
            if n >= budget || batch.quit {
                break;
            }
            budget -= n;
        }
        batch
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        if let Ok(addr) = self.listener.local_addr()
            && let Some(path) = addr.as_pathname()
            && let Ok(meta) = fs::symlink_metadata(path)
            && (meta.dev(), meta.ino()) == self.identity
        {
            let _ = fs::remove_file(path);
        }
    }
}

/// First rendered baseline per source line. A block can span many lines;
/// prefer the precise offsets mlux already extracts for exact-line yank.
pub(super) struct LineMap(Vec<(usize, u32)>);

impl LineMap {
    pub fn new(source: &str, lines: &[VisualLine]) -> Self {
        let mut starts = vec![0];
        starts.extend(source.match_indices('\n').map(|(i, _)| i + 1));
        let mut entries: Vec<_> = lines
            .iter()
            .filter_map(|vl| {
                let byte = vl
                    .md_offset
                    .or_else(|| vl.md_block_range.as_ref().map(|r| r.start))?;
                Some((starts.partition_point(|&s| s <= byte), vl.y_px))
            })
            .collect();
        entries.sort_unstable();
        entries.dedup_by_key(|e| e.0);
        Self(entries)
    }

    pub fn target(&self, line: usize, height: u32, max: u32) -> u32 {
        // Blank lines and markup without glyphs follow the preceding text.
        let idx = self.0.partition_point(|&(n, _)| n <= line);
        if idx == 0 {
            return 0;
        }
        self.0[idx - 1].1.saturating_sub(height / 3).min(max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn pair() -> (Client, UnixStream) {
        let (reader, writer) = UnixStream::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        (Client::new(reader), writer)
    }

    #[test]
    fn fragmented_snapshots_coalesce_without_losing_text() {
        let (mut client, mut tx) = pair();
        tx.write_all(br#"{"op":"update","line":2,"text":"a\n"#)
            .unwrap();
        assert!(client.read_batch().line.is_none());
        tx.write_all("å\"}\n{\"op\":\"cursor\",\"line\":3}\n".as_bytes())
            .unwrap();
        let batch = client.read_batch();
        assert_eq!(batch.text.as_deref(), Some("a\nå"));
        assert_eq!(batch.line, Some(3));
        assert!(!client.closed);
        drop(tx);
        assert!(client.read_batch().line.is_none());
        assert!(client.closed);
    }

    #[test]
    fn invalid_messages_do_not_block_later_frames() {
        let (mut client, mut tx) = pair();
        tx.write_all(b"oops\n{\"op\":\"cursor\",\"line\":0}\n{\"op\":\"quit\"}\n")
            .unwrap();
        let batch = client.read_batch();
        assert!(batch.quit);
        assert_eq!(batch.line, None);
    }

    #[test]
    fn overlong_frame_disconnects_client() {
        let (mut client, mut tx) = pair();
        client.frame.resize(MAX_FRAME, b'x');
        tx.write_all(b"\n").unwrap();
        assert!(client.read_batch().text.is_none());
        assert!(client.closed);
    }

    #[test]
    fn source_lines_use_precise_offsets_then_block_or_previous_line() {
        let source = "å\r\nwrapped text\n\nend";
        let vl = |y_px, md_offset| VisualLine {
            y_px,
            y_pt: 0.,
            md_offset,
            md_block_range: Some(0..source.len()),
            diff_status: None,
        };
        let mut last = vl(900, None);
        last.md_block_range = Some(18..source.len());
        let map = LineMap::new(
            source,
            &[vl(20, Some(0)), vl(300, Some(4)), vl(370, Some(12)), last],
        );
        assert_eq!(map.target(1, 150, 500), 0);
        assert_eq!(map.target(2, 150, 500), 250);
        assert_eq!(map.target(3, 150, 500), 250);
        assert_eq!(map.target(99, 150, 500), 500);
        assert_eq!(LineMap::new("", &[]).target(1, 150, 500), 0);
    }
}

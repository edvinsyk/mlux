//! Editor follow state and mapping from Markdown source lines to the viewport.
//! Transport framing and Unix socket lifetime live in a separate module.
mod transport;

use crate::frame::VisualLine;
use std::io;
use std::path::Path;

#[derive(Default)]
struct Batch {
    line: Option<usize>,
    text: Option<String>,
    quit: bool,
}

/// The viewer consumes an atomic snapshot, never a cursor for a newer
/// document applied to an older map. Keep at most one pending update.
pub(super) enum Action {
    Idle,
    Cursor(usize),
    Replace(String),
    Quit,
}

#[derive(Default)]
struct Follow {
    line: Option<usize>,
    pending: Batch,
}

impl Follow {
    fn queue(&mut self, batch: Batch) {
        if batch.text.is_some() {
            self.pending.text = batch.text;
        }
        self.pending.line = batch.line.or(self.pending.line);
        self.pending.quit |= batch.quit;
    }

    fn take(&mut self, current: Option<&str>) -> Action {
        let batch = std::mem::take(&mut self.pending);
        if batch.quit {
            return Action::Quit;
        }
        self.line = batch.line.or(self.line);
        if let Some(text) = batch.text
            && current != Some(text.as_str())
        {
            return Action::Replace(text);
        }
        batch.line.map_or(Action::Idle, Action::Cursor)
    }
}

pub(super) struct Editor {
    server: transport::Server,
    follow: Follow,
}

impl Editor {
    pub fn bind(path: &Path) -> anyhow::Result<Self> {
        Ok(Self {
            server: transport::Server::bind(path)?,
            follow: Follow::default(),
        })
    }

    pub fn line(&self) -> Option<usize> {
        self.follow.line
    }

    /// Keep draining the socket during compilation. Do not restart a slow
    /// build on every keystroke or sustained edits could starve the renderer.
    pub fn collect(&mut self) -> io::Result<bool> {
        let batch = self.server.read()?;
        self.follow.queue(batch);
        Ok(self.follow.pending.quit)
    }

    pub fn poll(&mut self, current: Option<&str>) -> io::Result<Action> {
        self.collect()?;
        Ok(self.follow.take(current))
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

    #[test]
    fn updates_received_during_a_build_remain_atomic() {
        let mut follow = Follow::default();
        for (line, text) in [(1, "old"), (2, "new")] {
            follow.queue(Batch {
                line: Some(line),
                text: Some(text.into()),
                quit: false,
            });
        }
        follow.queue(Batch {
            line: Some(3),
            ..Default::default()
        });
        assert_eq!(follow.line, None);
        assert!(matches!(follow.take(Some("old")), Action::Replace(s) if s == "new"));
        assert_eq!(follow.line, Some(3));
        assert!(matches!(follow.take(Some("new")), Action::Idle));
    }

    #[test]
    fn empty_first_snapshot_and_duplicate_have_distinct_effects() {
        let mut follow = Follow::default();
        let empty = || Batch {
            text: Some(String::new()),
            line: Some(1),
            quit: false,
        };
        follow.queue(empty());
        assert!(matches!(follow.take(None), Action::Replace(s) if s.is_empty()));
        follow.queue(empty());
        assert!(matches!(follow.take(Some("")), Action::Cursor(1)));
        follow.queue(empty());
        follow.queue(Batch {
            quit: true,
            ..Default::default()
        });
        assert!(matches!(follow.take(None), Action::Quit));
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

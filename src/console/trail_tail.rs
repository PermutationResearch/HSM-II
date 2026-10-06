use std::io::{Read, Seek, SeekFrom};

pub(super) const TRAIL_TAIL_CHUNK_BYTES: usize = 64 * 1024;
pub(super) const TRAIL_TAIL_MAX_LINE_BYTES: usize = 1024 * 1024;
pub(super) const TRAIL_TAIL_MAX_SCAN_BYTES: usize = 8 * 1024 * 1024;

/// Yield lines of a seekable reader from the last line backwards.
///
/// Reads fixed-size chunks and holds at most one chunk plus a partial line.
/// The line ceiling prevents an unterminated row from growing that partial
/// buffer without bound; the scan ceiling prevents invalid rows from turning
/// a tail request into a full-file scan. Crossing either ceiling returns an
/// explicit `InvalidData` error.
///
/// Semantics otherwise match `str::lines().rev()`: one trailing newline adds
/// no empty row, consecutive newlines do, and a trailing carriage return is
/// trimmed. Invalid UTF-8 is replaced rather than rejecting the entire trail.
pub(super) struct BackwardLines<R> {
    reader: R,
    pos: u64,
    pending: Vec<u8>,
    ready: Vec<Vec<u8>>,
    chunk: usize,
    max_line_bytes: usize,
    max_scan_bytes: usize,
    scanned_bytes: usize,
    finished: bool,
}

impl<R: Read + Seek> BackwardLines<R> {
    pub(super) fn new(reader: R, chunk: usize) -> std::io::Result<Self> {
        Self::with_limits(
            reader,
            chunk,
            TRAIL_TAIL_MAX_LINE_BYTES,
            TRAIL_TAIL_MAX_SCAN_BYTES,
        )
    }

    fn with_limits(
        mut reader: R,
        chunk: usize,
        max_line_bytes: usize,
        max_scan_bytes: usize,
    ) -> std::io::Result<Self> {
        let len = reader.seek(SeekFrom::End(0))?;
        let mut pos = len;
        let mut scanned_bytes = 0;
        if len > 0 {
            if max_scan_bytes == 0 {
                return Err(scan_budget_error(max_scan_bytes));
            }
            reader.seek(SeekFrom::Start(len - 1))?;
            let mut last = [0u8; 1];
            reader.read_exact(&mut last)?;
            scanned_bytes = 1;
            if last[0] == b'\n' {
                pos = len - 1;
            }
        }
        Ok(Self {
            reader,
            pos,
            pending: Vec::new(),
            ready: Vec::new(),
            chunk: chunk.max(1),
            max_line_bytes,
            max_scan_bytes,
            scanned_bytes,
            finished: len == 0,
        })
    }

    fn pull(&mut self) -> std::io::Result<()> {
        while self.ready.is_empty() && self.pos > 0 {
            let remaining_scan = self.max_scan_bytes.saturating_sub(self.scanned_bytes);
            if remaining_scan == 0 {
                return Err(scan_budget_error(self.max_scan_bytes));
            }
            let take = (self.chunk as u64).min(self.pos).min(remaining_scan as u64) as usize;
            self.pos -= take as u64;
            self.reader.seek(SeekFrom::Start(self.pos))?;
            let mut buf = vec![0u8; take];
            self.reader.read_exact(&mut buf)?;
            self.scanned_bytes += take;
            buf.extend_from_slice(&self.pending);
            self.pending = buf;
            if let Some(index) = self.pending.iter().position(|&b| b == b'\n') {
                // No bound check here: `pending` carried into this iteration is
                // always newline-free (see the `else` arm below), so any
                // newline found lies within the bytes just read this pass,
                // and every caller keeps chunk <= max_line_bytes. The sibling
                // `pending.len() > max_line_bytes` check below is what
                // actually catches an oversized unterminated line.
                let complete = self.pending.split_off(index + 1);
                self.pending.pop();
                self.ready = complete
                    .split(|&b| b == b'\n')
                    .map(|line| {
                        if line.len() > self.max_line_bytes {
                            Err(line_budget_error(self.max_line_bytes))
                        } else {
                            Ok(line.to_vec())
                        }
                    })
                    .collect::<std::io::Result<Vec<_>>>()?;
            } else if self.pending.len() > self.max_line_bytes {
                return Err(line_budget_error(self.max_line_bytes));
            }
        }
        Ok(())
    }
}

fn line_budget_error(max_line_bytes: usize) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!("trail row exceeds the {max_line_bytes}-byte limit"),
    )
}

fn scan_budget_error(max_scan_bytes: usize) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!("trail scan exceeds the {max_scan_bytes}-byte limit"),
    )
}

impl<R: Read + Seek> Iterator for BackwardLines<R> {
    type Item = std::io::Result<String>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        if self.ready.is_empty() {
            if let Err(error) = self.pull() {
                self.finished = true;
                return Some(Err(error));
            }
        }
        let mut line = match self.ready.pop() {
            Some(line) => line,
            None => {
                self.finished = true;
                std::mem::take(&mut self.pending)
            }
        };
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        Some(Ok(String::from_utf8_lossy(&line).into_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::io::Cursor;
    use std::rc::Rc;

    struct Counting<R> {
        inner: R,
        read: Rc<Cell<usize>>,
    }

    impl<R: Read> Read for Counting<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let count = self.inner.read(buf)?;
            self.read.set(self.read.get() + count);
            Ok(count)
        }
    }

    impl<R: Seek> Seek for Counting<R> {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    #[test]
    fn oversized_unterminated_line_fails_before_unbounded_allocation() {
        let read = Rc::new(Cell::new(0));
        let reader = Counting {
            inner: Cursor::new(vec![b'x'; 4096]),
            read: Rc::clone(&read),
        };
        let error = BackwardLines::with_limits(reader, 32, 128, 512)
            .expect("seekable")
            .next()
            .expect("one result")
            .expect_err("oversized line must fail closed");

        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(
            read.get() <= 512,
            "read {} bytes past the scan budget",
            read.get()
        );
    }

    #[test]
    fn invalid_rows_cannot_force_a_whole_file_scan() {
        let read = Rc::new(Cell::new(0));
        let reader = Counting {
            inner: Cursor::new("not-json\n".repeat(10_000).into_bytes()),
            read: Rc::clone(&read),
        };
        let results: Vec<_> = BackwardLines::with_limits(reader, 32, 128, 256)
            .expect("seekable")
            .collect();

        assert!(
            results.iter().any(Result::is_err),
            "scan budget must fail closed"
        );
        assert!(
            read.get() <= 256,
            "read {} bytes past the scan budget",
            read.get()
        );
    }
}

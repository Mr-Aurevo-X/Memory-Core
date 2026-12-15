//! Line reading that never loops on a persistent I/O error and never stops on bad UTF-8.
use std::io::{BufRead, ErrorKind};

/// Calls `f` with each line (without `\n` / `\r\n`), as raw bytes. Stops at end of input
/// or on the first error other than `Interrupted`.
pub fn for_each_line<R: BufRead>(mut reader: R, mut f: impl FnMut(&[u8])) {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => return,
            Ok(_) => {
                let mut line = buf.as_slice();
                if let Some(l) = line.strip_suffix(b"\n") {
                    line = l;
                }
                if let Some(l) = line.strip_suffix(b"\r") {
                    line = l;
                }
                f(line);
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
    }
}

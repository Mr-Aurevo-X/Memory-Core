use memcore_core::lines::for_each_line;
use std::io::{self, BufRead, Read};

/// A reader whose every read fails with the same (non-`Interrupted`) error.
struct AlwaysFails;
impl Read for AlwaysFails {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("disk unplugged"))
    }
}
impl BufRead for AlwaysFails {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Err(io::Error::other("disk unplugged"))
    }
    fn consume(&mut self, _: usize) {}
}

/// Interrupted once, then real data.
struct InterruptedOnce {
    done: bool,
    inner: io::Cursor<Vec<u8>>,
}
impl Read for InterruptedOnce {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.inner.read(b)
    }
}
impl BufRead for InterruptedOnce {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if !self.done {
            self.done = true;
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.inner.fill_buf()
    }
    fn consume(&mut self, n: usize) {
        self.inner.consume(n)
    }
}

#[test]
fn persistent_read_error_terminates() {
    let mut n = 0;
    for_each_line(AlwaysFails, |_| n += 1);
    assert_eq!(n, 0);
}

#[test]
fn interrupted_is_retried_and_lines_are_raw_bytes() {
    let r = InterruptedOnce { done: false, inner: io::Cursor::new(b"a\n\xff\xfe\nlast".to_vec()) };
    let mut got: Vec<Vec<u8>> = Vec::new();
    for_each_line(r, |l| got.push(l.to_vec()));
    assert_eq!(got, vec![b"a".to_vec(), b"\xff\xfe".to_vec(), b"last".to_vec()]);
}

#[test]
fn crlf_is_trimmed() {
    let mut got: Vec<Vec<u8>> = Vec::new();
    for_each_line(io::Cursor::new(b"x\r\ny\r\n".to_vec()), |l| got.push(l.to_vec()));
    assert_eq!(got, vec![b"x".to_vec(), b"y".to_vec()]);
}

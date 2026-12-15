#![windows_subsystem = "windows"]
//! Silent relay for Claude Code hooks: reads stdin, POSTs it raw to
//! http://127.0.0.1:<MEMCORE_PORT|3535>/hook, prints nothing, always exits 0.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const DEFAULT_PORT: u16 = 3535;
const TIMEOUT: Duration = Duration::from_millis(800);

fn port() -> u16 {
    std::env::var("MEMCORE_PORT")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(DEFAULT_PORT)
}

fn remaining(deadline: Instant) -> Option<Duration> {
    let d = deadline.saturating_duration_since(Instant::now());
    if d.is_zero() { None } else { Some(d) }
}

fn post(port: u16, body: &[u8]) -> std::io::Result<()> {
    let timed_out = || std::io::Error::from(std::io::ErrorKind::TimedOut);
    let deadline = Instant::now() + TIMEOUT;
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut s = TcpStream::connect_timeout(&addr, remaining(deadline).ok_or_else(timed_out)?)?;
    s.set_write_timeout(Some(remaining(deadline).ok_or_else(timed_out)?))?;
    let head = format!(
        "POST /hook HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes())?;
    s.write_all(body)?;
    s.flush()?;
    // Wait for the acknowledgement, within the remaining time budget.
    s.set_read_timeout(Some(remaining(deadline).ok_or_else(timed_out)?))?;
    let mut sink = [0u8; 256];
    let _ = s.read(&mut sink);
    Ok(())
}

/// Reads stdin on a thread; returns what was read once TIMEOUT elapses,
/// even if stdin is never closed.
fn read_stdin_bounded() -> Vec<u8> {
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin();
        let mut buf = [0u8; 8192];
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let deadline = Instant::now() + TIMEOUT;
    let mut body = Vec::new();
    while let Some(left) = remaining(deadline) {
        match rx.recv_timeout(left) {
            Ok(chunk) => body.extend_from_slice(&chunk),
            Err(_) => break, // end of stream (disconnect) or timeout
        }
    }
    body
}

fn run() {
    let body = read_stdin_bounded();
    if !body.is_empty() {
        let _ = post(port(), &body);
    }
}

fn main() {
    let _ = std::panic::catch_unwind(run);
    // explicit exit: a blocked reader thread must not keep the process alive.
    std::process::exit(0);
}

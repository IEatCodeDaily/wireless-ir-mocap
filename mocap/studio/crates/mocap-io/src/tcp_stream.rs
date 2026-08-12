//! TCP :8080 JPEG frame stream client.
//!
//! Protocol (firmware/main/camera_server.c): on connect the node sends
//! `FTMCS1 <width> <height>\n`, then frames `[4-byte big-endian length][JPEG]`.

use std::io::Read;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use anyhow::{anyhow, Result};

pub const FRAME_PORT: u16 = 8080;

pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub tick_us: u64,
    pub cap_us: u64,
    pub jpeg: Vec<u8>,
}

/// Connect to `host:8080`, read the header, grab one length-prefixed JPEG.
pub fn grab_one_frame(host: &str) -> Result<Frame> {
    let sa = (host, FRAME_PORT)
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| anyhow!("resolve failed"))?;
    let mut stream = TcpStream::connect_timeout(&sa, Duration::from_millis(500))?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;

    let header = read_line(&mut stream)?;
    let header_str = String::from_utf8_lossy(&header);
    let parts: Vec<&str> = header_str.split_whitespace().collect();
    if parts.len() < 3 || parts[0] != "FTMCS1" {
        return Err(anyhow!("bad stream header: {:?}", header_str));
    }
    let width: usize = parts[1].parse()?;
    let height: usize = parts[2].parse()?;

    // Per-frame header (firmware/main/camera_server.c send_jpeg):
    //   'T' | tick_us LE64 | cap_us LE64 | jpeg_len BE32   (21 bytes), then jpeg.
    let mut hdr = [0u8; 21];
    stream.read_exact(&mut hdr)?;
    if hdr[0] != b'T' {
        return Err(anyhow!(
            "bad frame marker 0x{:02X} (expected 'T')",
            hdr[0]
        ));
    }
    let tick_us = u64::from_le_bytes(hdr[1..9].try_into().unwrap());
    let cap_us = u64::from_le_bytes(hdr[9..17].try_into().unwrap());
    let len = u32::from_be_bytes(hdr[17..21].try_into().unwrap()) as usize;
    if len == 0 || len > 4_000_000 {
        return Err(anyhow!("implausible frame length {len}"));
    }
    let mut jpeg = vec![0u8; len];
    stream.read_exact(&mut jpeg)?;
    Ok(Frame {
        width,
        height,
        tick_us,
        cap_us,
        jpeg,
    })
}

/// Grab multiple frames from a node's TCP:8080 stream (for calibration).
pub fn grab_frames(host: &str, count: usize) -> Result<Vec<Frame>> {
    let sa = (host, FRAME_PORT)
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| anyhow!("resolve failed"))?;
    let mut stream = TcpStream::connect_timeout(&sa, Duration::from_millis(500))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let header = read_line(&mut stream)?;
    let header_str = String::from_utf8_lossy(&header);
    let parts: Vec<&str> = header_str.split_whitespace().collect();
    if parts.len() < 3 || parts[0] != "FTMCS1" {
        return Err(anyhow!("bad stream header: {:?}", header_str));
    }
    let width: usize = parts[1].parse()?;
    let height: usize = parts[2].parse()?;
    let mut frames = Vec::with_capacity(count);
    for _ in 0..count {
        let mut hdr = [0u8; 21];
        if stream.read_exact(&mut hdr).is_err() {
            break;
        }
        if hdr[0] != b'T' {
            break;
        }
        let tick_us = u64::from_le_bytes(hdr[1..9].try_into().unwrap());
        let cap_us = u64::from_le_bytes(hdr[9..17].try_into().unwrap());
        let len = u32::from_be_bytes(hdr[17..21].try_into().unwrap()) as usize;
        if len == 0 || len > 4_000_000 {
            break;
        }
        let mut jpeg = vec![0u8; len];
        if stream.read_exact(&mut jpeg).is_err() {
            break;
        }
        frames.push(Frame {
            width,
            height,
            tick_us,
            cap_us,
            jpeg,
        });
    }
    Ok(frames)
}

fn read_line(stream: &mut TcpStream) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = stream.read(&mut byte)?;
        if n == 0 {
            return Err(anyhow!("EOF reading stream header"));
        }
        if byte[0] == b'\n' {
            break;
        }
        buf.push(byte[0]);
    }
    Ok(buf)
}

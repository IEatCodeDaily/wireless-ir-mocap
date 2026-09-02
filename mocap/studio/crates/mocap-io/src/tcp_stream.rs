//! TCP :8080 camera frame stream client.
//!
//! Protocol (firmware/main/camera_server.c): on connect the node sends
//! `FTMCS1 <width> <height>\n`, then a 21-byte frame header followed by the
//! payload. Only marker `G` is accepted; network JPEG is intentionally blocked.

use std::io::Read;
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Result};

pub const FRAME_PORT: u16 = 8080;

#[derive(Clone)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub tick_us: u64,
    pub cap_us: u64,
    pub is_gray: bool,
    /// Packed 8-bit Y pixels. `is_gray` remains for shared calibration types.
    pub data: Vec<u8>,
    /// Monotonic source revision assigned by the host's continuous reader.
    pub source_sequence: u64,
    /// Frames overwritten in the latest-only slot before an HTTP consumer read them.
    pub source_replaced: u64,
    pub arrival_unix_us: u64,
}

/// One persistent firmware camera connection. The node already emits a
/// continuous framed stream, so retaining this socket avoids a TCP handshake,
/// stream banner, allocation churn, and discarded frames on every HTTP pull.
pub struct FrameStream {
    stream: TcpStream,
    width: usize,
    height: usize,
}

impl FrameStream {
    pub fn connect(host: &str) -> Result<Self> {
        let sa = (host, FRAME_PORT)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| anyhow!("resolve failed"))?;
        Self::connect_addr(sa)
    }

    fn connect_addr(sa: SocketAddr) -> Result<Self> {
        let mut stream = TcpStream::connect_timeout(&sa, Duration::from_millis(500))?;
        stream.set_read_timeout(Some(Duration::from_millis(250)))?;
        stream.set_nodelay(true)?;
        let header = read_line(&mut stream, 128, Duration::from_secs(2))?;
        let header_str = String::from_utf8_lossy(&header);
        let parts: Vec<&str> = header_str.split_whitespace().collect();
        if parts.len() < 3 || parts[0] != "FTMCS1" {
            return Err(anyhow!("bad stream header: {:?}", header_str));
        }
        let width: usize = parts[1].parse()?;
        let height: usize = parts[2].parse()?;
        validate_dimensions(width, height)?;
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
        Ok(Self {
            stream,
            width,
            height,
        })
    }

    pub fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    pub fn next_frame(&mut self) -> Result<Frame> {
        // Per-frame header:
        // marker | tick_us LE64 | cap_us LE64 | payload_len BE32, then payload.
        let mut hdr = [0u8; 21];
        self.stream.read_exact(&mut hdr)?;
        let is_gray = match hdr[0] {
            b'T' => return Err(anyhow!("TCP JPEG is disabled; use native USB for JPEG")),
            b'G' => true,
            _ => return Err(anyhow!("bad frame marker 0x{:02X}", hdr[0])),
        };
        let tick_us = u64::from_le_bytes(hdr[1..9].try_into().unwrap());
        let cap_us = u64::from_le_bytes(hdr[9..17].try_into().unwrap());
        let len = u32::from_be_bytes(hdr[17..21].try_into().unwrap()) as usize;
        if len == 0 || len > 4_000_000 {
            return Err(anyhow!("implausible frame length {len}"));
        }
        let mut data = vec![0u8; len];
        self.stream.read_exact(&mut data)?;
        validate_payload_size(is_gray, self.width, self.height, data.len())?;
        Ok(Frame {
            width: self.width,
            height: self.height,
            tick_us,
            cap_us,
            is_gray,
            data,
            source_sequence: 0,
            source_replaced: 0,
            arrival_unix_us: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_micros() as u64,
        })
    }

    pub fn shutdown(&self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

struct LatestState {
    revision: u64,
    replaced: u64,
    frame: Option<Frame>,
    error: Option<String>,
    stopped: bool,
}

/// Continuously drains one firmware stream and retains only its newest frame.
/// Camera preview is deliberately lossy: low latency and current synchronized
/// timestamps matter more than delivering every image queued by TCP.
pub struct LatestFrameStream {
    control: TcpStream,
    state: Arc<(Mutex<LatestState>, Condvar)>,
    last_delivered: u64,
    reader: Option<JoinHandle<()>>,
    width: usize,
    height: usize,
}

impl LatestFrameStream {
    pub fn connect(host: &str) -> Result<Self> {
        Self::from_source(FrameStream::connect(host)?, host)
    }

    fn from_source(mut source: FrameStream, label: &str) -> Result<Self> {
        let control = source.stream.try_clone()?;
        let (width, height) = source.dimensions();
        let state = Arc::new((
            Mutex::new(LatestState {
                revision: 0,
                replaced: 0,
                frame: None,
                error: None,
                stopped: false,
            }),
            Condvar::new(),
        ));
        let reader_state = state.clone();
        let reader = std::thread::Builder::new()
            .name(format!("tcp-camera-{label}"))
            .spawn(move || loop {
                match source.next_frame() {
                    Ok(frame) => {
                        let (lock, changed) = &*reader_state;
                        let mut slot = lock.lock().unwrap_or_else(|error| error.into_inner());
                        if slot.frame.is_some() {
                            slot.replaced = slot.replaced.wrapping_add(1);
                        }
                        slot.revision = slot.revision.wrapping_add(1).max(1);
                        slot.frame = Some(frame);
                        changed.notify_all();
                    }
                    Err(error) => {
                        let (lock, changed) = &*reader_state;
                        let mut slot = lock.lock().unwrap_or_else(|inner| inner.into_inner());
                        slot.error = Some(error.to_string());
                        slot.stopped = true;
                        changed.notify_all();
                        break;
                    }
                }
            })?;
        Ok(Self {
            control,
            state,
            last_delivered: 0,
            reader: Some(reader),
            width,
            height,
        })
    }

    #[cfg(test)]
    fn connect_addr(address: SocketAddr) -> Result<Self> {
        Self::from_source(FrameStream::connect_addr(address)?, "test")
    }

    pub fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    pub fn next_frame(&mut self) -> Result<Frame> {
        let deadline = Instant::now() + Duration::from_secs(3);
        let (lock, changed) = &*self.state;
        let mut slot = lock.lock().unwrap_or_else(|error| error.into_inner());
        loop {
            if slot.revision != self.last_delivered {
                self.last_delivered = slot.revision;
                let sequence = slot.revision;
                let replaced = slot.replaced;
                return slot
                    .frame
                    .take()
                    .map(|mut frame| {
                        frame.source_sequence = sequence;
                        frame.source_replaced = replaced;
                        frame
                    })
                    .ok_or_else(|| anyhow!("TCP camera published an empty frame slot"));
            }
            if slot.stopped {
                return Err(anyhow!(
                    "TCP camera reader stopped: {}",
                    slot.error.as_deref().unwrap_or("stream closed")
                ));
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(anyhow!("timeout waiting for next TCP camera frame"));
            }
            let (next, timeout) = changed
                .wait_timeout(slot, deadline - now)
                .unwrap_or_else(|error| error.into_inner());
            slot = next;
            if timeout.timed_out() && slot.revision == self.last_delivered {
                return Err(anyhow!("timeout waiting for next TCP camera frame"));
            }
        }
    }
}

impl Drop for LatestFrameStream {
    fn drop(&mut self) {
        let _ = self.control.shutdown(Shutdown::Both);
        if let Some(reader) = self.reader.take() {
            /* A broken Windows socket/driver must never make a registry clear
             * wait forever. Shutdown normally wakes the blocking read at once;
             * retain a short grace period, then detach the reader if the OS has
             * not released it. The reader owns only its source socket and
             * Arc<LatestState>, so detaching cannot access this object. */
            let deadline = Instant::now() + Duration::from_millis(500);
            while !reader.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if reader.is_finished() {
                let _ = reader.join();
            }
        }
    }
}

/// Connect to `host:8080` and grab one raw grayscale frame.
pub fn grab_one_frame(host: &str) -> Result<Frame> {
    FrameStream::connect(host)?.next_frame()
}

/// Grab multiple frames from a node's TCP:8080 stream (for calibration).
pub fn grab_frames(host: &str, count: usize) -> Result<Vec<Frame>> {
    let sa = (host, FRAME_PORT)
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| anyhow!("resolve failed"))?;
    let mut stream = TcpStream::connect_timeout(&sa, Duration::from_millis(500))?;
    stream.set_read_timeout(Some(Duration::from_millis(250)))?;
    let header = read_line(&mut stream, 128, Duration::from_secs(2))?;
    let header_str = String::from_utf8_lossy(&header);
    let parts: Vec<&str> = header_str.split_whitespace().collect();
    if parts.len() < 3 || parts[0] != "FTMCS1" {
        return Err(anyhow!("bad stream header: {:?}", header_str));
    }
    let width: usize = parts[1].parse()?;
    let height: usize = parts[2].parse()?;
    validate_dimensions(width, height)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut frames = Vec::with_capacity(count);
    for _ in 0..count {
        let mut hdr = [0u8; 21];
        if stream.read_exact(&mut hdr).is_err() {
            break;
        }
        let is_gray = match hdr[0] {
            b'T' => return Err(anyhow!("TCP JPEG is disabled; use native USB for JPEG")),
            b'G' => true,
            _ => break,
        };
        let tick_us = u64::from_le_bytes(hdr[1..9].try_into().unwrap());
        let cap_us = u64::from_le_bytes(hdr[9..17].try_into().unwrap());
        let len = u32::from_be_bytes(hdr[17..21].try_into().unwrap()) as usize;
        if len == 0 || len > 4_000_000 {
            break;
        }
        let mut data = vec![0u8; len];
        if stream.read_exact(&mut data).is_err() {
            break;
        }
        validate_payload_size(is_gray, width, height, data.len())?;
        frames.push(Frame {
            width,
            height,
            tick_us,
            cap_us,
            is_gray,
            data,
            source_sequence: 0,
            source_replaced: 0,
            arrival_unix_us: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_micros() as u64,
        });
    }
    Ok(frames)
}

fn validate_payload_size(is_gray: bool, width: usize, height: usize, len: usize) -> Result<()> {
    if is_gray {
        let expected = width
            .checked_mul(height)
            .ok_or_else(|| anyhow!("frame dimensions overflow: {width}x{height}"))?;
        if len != expected {
            return Err(anyhow!(
                "gray frame length {len} does not match {width}x{height} ({expected})"
            ));
        }
    }
    Ok(())
}

fn validate_dimensions(width: usize, height: usize) -> Result<()> {
    if !matches!(
        (width, height),
        (320, 240) | (640, 480) | (1280, 720) | (1280, 1024) | (1920, 1080)
    ) {
        return Err(anyhow!("unsupported stream dimensions {width}x{height}"));
    }
    Ok(())
}

fn read_line(stream: &mut TcpStream, max_len: usize, timeout: Duration) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    let deadline = Instant::now() + timeout;
    loop {
        if Instant::now() >= deadline {
            return Err(anyhow!("timeout reading stream header"));
        }
        match stream.read(&mut byte) {
            Ok(0) => return Err(anyhow!("EOF reading stream header")),
            Ok(_) => {}
            Err(ref error)
                if error.kind() == std::io::ErrorKind::TimedOut
                    || error.kind() == std::io::ErrorKind::WouldBlock =>
            {
                continue;
            }
            Err(error) => return Err(error.into()),
        }
        if byte[0] == b'\n' {
            break;
        }
        buf.push(byte[0]);
        if buf.len() > max_len {
            return Err(anyhow!("stream header exceeded {max_len} bytes"));
        }
    }
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::mpsc;

    #[test]
    fn latest_stream_drains_backlog_and_keeps_newest_frame() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (complete_tx, complete_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.write_all(b"FTMCS1 320 240\n").unwrap();
            let pixels = 320 * 240;
            for value in 1u8..=12 {
                let mut header = [0u8; 21];
                header[0] = b'G';
                header[9..17].copy_from_slice(&(value as u64).to_le_bytes());
                header[17..21].copy_from_slice(&(pixels as u32).to_be_bytes());
                socket.write_all(&header).unwrap();
                socket.write_all(&vec![value; pixels]).unwrap();
            }
            complete_tx.send(()).unwrap();
        });
        let mut stream = LatestFrameStream::connect_addr(address).unwrap();
        complete_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let frame = stream.next_frame().unwrap();
        assert_eq!(frame.cap_us, 12);
        assert_eq!(frame.data[0], 12);
        assert_eq!(frame.source_sequence, 12);
        assert_eq!(frame.source_replaced, 11);
        assert!(frame.arrival_unix_us > 0);
        drop(stream);
        server.join().unwrap();
    }
}

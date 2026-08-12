//! Wi-Fi TCP :8081 command session (cmd_server mirror of the console).
//!
//! Per command: open a fresh connection, consume the initial prompt, send
//! `<cmd>\n`, read to the next prompt, close. The firmware accepts one client
//! at a time, so we don't hold the connection open.

use std::io::Read;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};

use crate::serial::{clean_response, parse_status, StatusResponse};

const CMD_PORT: u16 = 8081;
const PROMPT: &[u8] = b"ftmcs>";

pub struct NetworkSession {
    host: String,
}

impl NetworkSession {
    pub fn new(host: impl Into<String>) -> Self {
        Self { host: host.into() }
    }

    pub fn command(&self, cmd: &str) -> Result<String> {
        // M1: reject injected newlines.
        if cmd.contains('\n') || cmd.contains('\r') {
            return Err(anyhow!("command contains newline"));
        }
        // H1: connect with a 500ms timeout (not the OS default ~21s).
        let sa = (self.host.as_str(), CMD_PORT)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| anyhow!("resolve failed for {}", self.host))?;
        let mut stream = TcpStream::connect_timeout(&sa, Duration::from_millis(500))?;
        stream.set_read_timeout(Some(Duration::from_millis(500)))?;
        stream.set_write_timeout(Some(Duration::from_millis(500)))?;

        // Consume the initial banner/prompt.
        let _ = read_until_prompt(&mut stream, Duration::from_secs(2))?;
        // Send command.
        stream.write_cmd(cmd)?;
        // Read response up to the next prompt.
        let raw = read_until_prompt(&mut stream, Duration::from_secs(3))?;
        Ok(clean_response(&raw, cmd))
    }

    pub fn status(&self) -> Result<StatusResponse> {
        let out = self.command("status")?;
        parse_status(&out).ok_or_else(|| anyhow!("could not parse status: {:?}", out))
    }
}

trait CmdWrite {
    fn write_cmd(&mut self, cmd: &str) -> Result<()>;
}
impl CmdWrite for TcpStream {
    fn write_cmd(&mut self, cmd: &str) -> Result<()> {
        use std::io::Write;
        self.write_all(format!("{}\n", cmd).as_bytes())?;
        self.flush()?;
        Ok(())
    }
}

fn read_until_prompt(stream: &mut TcpStream, timeout: Duration) -> Result<String> {
    let deadline = Instant::now() + timeout;
    let mut buf: Vec<u8> = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if Instant::now() >= deadline {
            return Err(anyhow!("timeout waiting for prompt"));
        }
        match stream.read(&mut byte) {
            Ok(0) => return Err(anyhow!("connection closed")),
            Ok(_) => {
                buf.push(byte[0]);
                if buf.ends_with(PROMPT) {
                    break;
                }
            }
            Err(ref e)
                if e.kind() == std::io::ErrorKind::TimedOut
                    || e.kind() == std::io::ErrorKind::WouldBlock =>
            {
                continue;
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

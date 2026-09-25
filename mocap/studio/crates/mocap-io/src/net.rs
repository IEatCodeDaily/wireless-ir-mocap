//! Wi-Fi TCP :8081 command session (cmd_server mirror of the console).
//!
//! Per command: open a fresh connection, consume the initial prompt, send
//! `<cmd>\n`, read to the next prompt, close. The firmware accepts one client
//! at a time, so we don't hold the connection open.

use std::collections::HashMap;
use std::io::Read;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};

use crate::serial::{clean_response, parse_status, StatusResponse};

const CMD_PORT: u16 = 8081;
const PROMPT: &[u8] = b"ftmcs>";

/* Firmware redirects process-wide stdout while executing a network command,
 * so each node intentionally serves one command client at a time. Discovery,
 * preview setup, and manual controls run on different host threads; serialize
 * them per address here so a status probe cannot occupy the only firmware
 * client slot and make the real command time out behind it. */
static HOST_GATES: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();

fn host_gate(host: &str) -> Result<Arc<Mutex<()>>> {
    let gates = HOST_GATES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut gates = gates
        .lock()
        .map_err(|_| anyhow!("network command gate registry poisoned"))?;
    Ok(gates
        .entry(host.to_ascii_lowercase())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone())
}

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
        let gate = host_gate(&self.host)?;
        let _command_guard = gate
            .lock()
            .map_err(|_| anyhow!("network command gate poisoned for {}", self.host))?;
        // Allow an initial SYN retransmission on this host's 1s initial RTO.
        // The old 500ms bound failed healthy-node controls on a single lost
        // handshake packet. Keep the wait bounded and never replay commands.
        let sa = (self.host.as_str(), CMD_PORT)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| anyhow!("resolve failed for {}", self.host))?;
        let mut stream = TcpStream::connect_timeout(&sa, Duration::from_secs(2))
            .map_err(|error| anyhow!("TCP connect to {sa} failed: {error}"))?;
        stream.set_read_timeout(Some(Duration::from_millis(500)))?;
        stream.set_write_timeout(Some(Duration::from_millis(500)))?;

        // Consume the initial banner/prompt.
        let _ = read_until_prompt(&mut stream, Duration::from_secs(2), false)?;
        // Send command.
        stream.write_cmd(cmd)?;
        // Read response up to the next prompt.
        /* Camera mode changes may synchronously stop two RTOS workers and
         * rebuild esp-camera before replying. Keep discovery's connect/banner
         * bounds short, but do not misreport a healthy long-running command as
         * a Wi-Fi failure after only three seconds. */
        /* `restart` deliberately resets the MCU before it can emit another
         * prompt. Treat its explicit acknowledgement followed by EOF/RST as
         * success; every other command still requires a complete prompt. */
        /* "no reply" marks the command as delivered: callers must not replay
         * it (a replayed `mode live` restarts the camera). */
        let raw = read_until_prompt(
            &mut stream,
            Duration::from_secs(15),
            command_allows_disconnect(cmd),
        )
        .map_err(|error| anyhow!("no reply to `{cmd}`: {error}"))?;
        Ok(clean_response(&raw, cmd))
    }

    pub fn status(&self) -> Result<StatusResponse> {
        let out = self.command("status")?;
        parse_status(&out).ok_or_else(|| anyhow!("could not parse status: {:?}", out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_gates_are_shared_per_host_only() {
        let first = host_gate("192.168.137.10").unwrap();
        let same = host_gate("192.168.137.10").unwrap();
        let other = host_gate("192.168.137.11").unwrap();
        assert!(Arc::ptr_eq(&first, &same));
        assert!(!Arc::ptr_eq(&first, &other));
    }

    #[test]
    fn only_the_exact_restart_command_can_complete_without_a_prompt() {
        assert!(command_allows_disconnect("restart"));
        assert!(command_allows_disconnect("ReStArT"));
        assert!(!command_allows_disconnect("restart now"));
        assert!(!command_allows_disconnect("mode off"));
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

fn command_allows_disconnect(cmd: &str) -> bool {
    cmd.eq_ignore_ascii_case("restart")
}

fn read_until_prompt(
    stream: &mut TcpStream,
    timeout: Duration,
    accept_restart_disconnect: bool,
) -> Result<String> {
    let deadline = Instant::now() + timeout;
    let mut buf: Vec<u8> = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if Instant::now() >= deadline {
            return Err(anyhow!("timeout waiting for prompt"));
        }
        match stream.read(&mut byte) {
            /* The MCU can reset before its flushed `restarting...` bytes
             * reach the Windows TCP stack. We have already consumed the
             * initial prompt and written exactly `restart`, so EOF/RST here
             * is the device's expected terminal response. */
            Ok(0) if accept_restart_disconnect => break,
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
            Err(e)
                if accept_restart_disconnect
                    && matches!(
                        e.kind(),
                        std::io::ErrorKind::ConnectionReset
                            | std::io::ErrorKind::ConnectionAborted
                            | std::io::ErrorKind::BrokenPipe
                    ) =>
            {
                break;
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

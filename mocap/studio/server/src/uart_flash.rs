#![cfg(windows)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const BOOTLOADER: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../firmware/ftm_clocksync/build-perf/bootloader/bootloader.bin"
));
const PARTITIONS: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../firmware/ftm_clocksync/build-perf/partition_table/partition-table.bin"
));
const OTA_DATA: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../firmware/ftm_clocksync/build-perf/ota_data_initial.bin"
));
const APPLICATION: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../firmware/ftm_clocksync/build-perf/ftm_clocksync.bin"
));

fn validate_port(port: &str) -> Result<String, String> {
    let port = port.trim().to_ascii_uppercase();
    let digits = port
        .strip_prefix("COM")
        .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()))
        .ok_or_else(|| "UART port must be COM followed by digits".to_string())?;
    let number = digits
        .parse::<u16>()
        .map_err(|_| "invalid UART port".to_string())?;
    if !(1..=255).contains(&number) {
        return Err("UART port must be between COM1 and COM255".into());
    }
    Ok(format!("COM{number}"))
}

fn find_esptool() -> Result<PathBuf, String> {
    if let Ok(root) = std::env::var("IDF_PYTHON_ENV_PATH") {
        let path = PathBuf::from(root).join("Scripts").join("esptool.exe");
        if path.is_file() {
            return Ok(path);
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let root = PathBuf::from(profile).join(".espressif").join("python_env");
        if let Ok(entries) = fs::read_dir(root) {
            let mut tools: Vec<_> = entries
                .flatten()
                .map(|e| e.path().join("Scripts").join("esptool.exe"))
                .filter(|p| p.is_file())
                .collect();
            tools.sort();
            if let Some(tool) = tools.pop() {
                return Ok(tool);
            }
        }
    }
    Err("Espressif esptool.exe was not found; install ESP-IDF Tools first".into())
}

fn validate_firmware(firmware: &[u8]) -> Result<(), String> {
    if firmware.len() < 64 * 1024 || firmware.len() > 0x400000 {
        return Err(format!(
            "application image size {} is outside the 64 KiB–4 MiB range",
            firmware.len()
        ));
    }
    if firmware.first() != Some(&0xe9) {
        return Err("not an ESP application image (missing 0xE9 header)".into());
    }
    /* UART provisioning writes a complete bootloader/partition/otadata/app
     * bundle. Mixing an arbitrary uploaded app with build-time artifacts can
     * create an unbootable partition contract, so fail closed unless Studio
     * was built against this exact application image. */
    if firmware != APPLICATION {
        return Err(
            "application does not match Studio's embedded UART firmware bundle; rebuild Studio after building the canonical build-perf firmware"
                .into(),
        );
    }
    Ok(())
}

pub fn flash(port: String, firmware: Vec<u8>) -> Result<String, String> {
    let port = validate_port(&port)?;
    validate_firmware(&firmware)?;
    let tool = find_esptool()?;
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp =
        std::env::temp_dir().join(format!("ftmcs-uart-flash-{}-{unique}", std::process::id()));
    fs::create_dir(&temp).map_err(|e| format!("could not create flash workspace: {e}"))?;
    let result = (|| {
        let app = temp.join("application.bin");
        let boot = temp.join("bootloader.bin");
        let parts = temp.join("partition-table.bin");
        let ota = temp.join("ota_data_initial.bin");
        fs::write(&app, &firmware).map_err(|e| e.to_string())?;
        fs::write(&boot, BOOTLOADER).map_err(|e| e.to_string())?;
        fs::write(&parts, PARTITIONS).map_err(|e| e.to_string())?;
        fs::write(&ota, OTA_DATA).map_err(|e| e.to_string())?;
        let inspect = Command::new(&tool)
            .args(["--chip", "esp32s3", "image_info"])
            .arg(&app)
            .output()
            .map_err(|e| format!("could not validate image: {e}"))?;
        if !inspect.status.success() {
            return Err(format!(
                "esptool rejected image: {}",
                String::from_utf8_lossy(&inspect.stderr).trim()
            ));
        }
        let output = Command::new(&tool)
            .args([
                "--chip",
                "esp32s3",
                "--port",
                &port,
                "--baud",
                "460800",
                "--before",
                "default_reset",
                "--after",
                "hard_reset",
                "write_flash",
                "--flash_mode",
                "dio",
                "--flash_size",
                "16MB",
                "--flash_freq",
                "80m",
                "0x0",
            ])
            .arg(&boot)
            .arg("0x8000")
            .arg(&parts)
            .arg("0xf000")
            .arg(&ota)
            .arg("0x20000")
            .arg(&app)
            .output()
            .map_err(|e| format!("could not start esptool: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "UART flash failed on {port}. Hold BOOT while resetting, then retry.\n{}{}",
                String::from_utf8_lossy(&output.stdout).trim(),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(format!("Flashed and verified {port} ({} bytes). Node restarted; NVS configuration was preserved.",firmware.len()))
    })();
    let _ = fs::remove_dir_all(&temp);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_the_application_embedded_with_the_uart_bundle() {
        assert!(validate_firmware(APPLICATION).is_ok());
        let mut different = APPLICATION.to_vec();
        different[128] ^= 1;
        assert!(validate_firmware(&different)
            .unwrap_err()
            .contains("does not match"));
    }
}

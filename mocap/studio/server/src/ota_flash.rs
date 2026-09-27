use std::fs;
use std::net::Ipv4Addr;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
const CURL: &str = "curl.exe";
#[cfg(not(windows))]
const CURL: &str = "curl";

const OTA_ATTEMPTS: usize = 2;
const REBOOT_VERIFY_SECS: u64 = 35;

fn success_with_metrics(
    body: &str,
    attempt: usize,
    attempt_elapsed: Duration,
    total_elapsed: Duration,
    bytes: usize,
) -> String {
    let mut value = serde_json::from_str::<serde_json::Value>(body)
        .unwrap_or_else(|_| serde_json::json!({"ok": true, "message": body}));
    if let Some(object) = value.as_object_mut() {
        object.insert("attempt".into(), attempt.into());
        object.insert(
            "attempt_ms".into(),
            (attempt_elapsed.as_millis() as u64).into(),
        );
        object.insert("total_ms".into(), (total_elapsed.as_millis() as u64).into());
        object.insert("bytes".into(), (bytes as u64).into());
        let throughput = if total_elapsed.is_zero() {
            0
        } else {
            (bytes as f64 / total_elapsed.as_secs_f64()).round() as u64
        };
        object.insert("average_bytes_per_sec".into(), throughput.into());
    }
    serde_json::to_string(&value).unwrap_or_else(|_| body.to_string())
}

fn health(address: Ipv4Addr) -> Option<(String, String)> {
    let output = Command::new(CURL)
        .args([
            "--silent",
            "--show-error",
            "--max-time",
            "3",
            &format!("http://{address}:8082/health"),
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    Some((
        value.get("build_id")?.as_str()?.to_string(),
        value.get("partition")?.as_str()?.to_string(),
    ))
}

fn build_changed(previous: Option<&(String, String)>, current: &(String, String)) -> bool {
    previous.is_some_and(|old| old.0 != current.0)
}

pub fn upload(ip: &str, token: &str, firmware: &[u8]) -> Result<String, String> {
    let address: Ipv4Addr = ip
        .parse()
        .map_err(|_| "invalid node IPv4 address".to_string())?;
    if address.octets()[0..3] != [192, 168, 137] {
        return Err("OTA is restricted to nodes on the 192.168.137.0/24 hotspot".into());
    }
    if token.is_empty()
        || token.len() > 128
        || !token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    {
        return Err("invalid OTA token".into());
    }
    if firmware.len() < 64 * 1024
        || firmware.len() > 4 * 1024 * 1024
        || firmware.first() != Some(&0xe9)
    {
        return Err("invalid ESP application image".into());
    }
    let previous = health(address);
    let upload_started = Instant::now();

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let image_path =
        std::env::temp_dir().join(format!("ftmcs-ota-{}-{unique}.bin", std::process::id()));
    fs::write(&image_path, firmware)
        .map_err(|error| format!("could not stage OTA image: {error}"))?;
    let result = (|| {
        /* Keep each attempt short enough to recover from a dead hotspot TCP
         * flow. ESP-IDF safely erases/restarts the inactive OTA partition on
         * the next esp_ota_begin(), so retrying the whole image is idempotent.
         * Command is used directly, never a shell, so validated values cannot
         * become command injection. */
        let staged = image_path.to_string_lossy().replace('\\', "/");
        let max_time_secs = ((firmware.len() as u64 + 24 * 1024 - 1) / (24 * 1024) + 90)
            .max(180)
            .to_string();
        let mut failures = Vec::new();
        for attempt in 1..=OTA_ATTEMPTS {
            let attempt_started = Instant::now();
            let output = Command::new(CURL)
                .args([
                    "--http1.0",
                    "--fail-with-body",
                    "--silent",
                    "--show-error",
                    "--connect-timeout",
                    "5",
                    "--max-time",
                    &max_time_secs,
                    /* Sector erase/write can temporarily stop socket progress.
                     * Treat only a full minute below 128 B/s as a dead flow;
                     * the former 4 KiB/s / 15 s threshold killed healthy OTA
                     * writes midway through a flash erase. */
                    "--speed-limit",
                    "128",
                    "--speed-time",
                    "60",
                    "--limit-rate",
                    "24k",
                    /* Keep the response body clean on success, but attach
                     * transport evidence to stderr on both success/failure.
                     * A reset after the complete Content-Length is materially
                     * different from a mid-image reset and must be visible to
                     * the retry/diagnostic path. */
                    "--write-out",
                    "%{stderr}mocap_ota_stats uploaded=%{size_upload} speed=%{speed_upload} time=%{time_total} http=%{http_code}",
                    "-H",
                    "Expect:",
                    "-H",
                    "Content-Type: application/octet-stream",
                    "-H",
                    &format!("X-OTA-Token: {token}"),
                    "--data-binary",
                    &format!("@{staged}"),
                    &format!("http://{address}:8082/ota"),
                ])
                .output()
                .map_err(|error| format!("could not run curl: {error}"))?;
            let body = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if output.status.success() {
                return Ok(success_with_metrics(
                    &body,
                    attempt,
                    attempt_started.elapsed(),
                    upload_started.elapsed(),
                    firmware.len(),
                ));
            }

            let error = String::from_utf8_lossy(&output.stderr).trim().to_string();
            failures.push(format!(
                "attempt {attempt}/{OTA_ATTEMPTS}: {}",
                if body.is_empty() {
                    error
                } else {
                    format!("{body}; {error}")
                }
            ));

            /* A node normally reboots before curl receives the final response.
             * Verify identity before deciding that this attempt failed. */
            let deadline = Instant::now() + Duration::from_secs(REBOOT_VERIFY_SECS);
            while Instant::now() < deadline {
                thread::sleep(Duration::from_millis(750));
                if let Some(current) = health(address) {
                    /* A partition swap alone is not proof of a successful update:
                     * the same old image may exist in both OTA slots, or the new
                     * image may have rolled back. Only a changed application build
                     * identity can verify this request. */
                    if build_changed(previous.as_ref(), &current) {
                        let body = format!(
                            "{{\"ok\":true,\"message\":\"OTA accepted; reboot verified after response reset\",\"build_id\":\"{}\",\"partition\":\"{}\"}}",
                            current.0, current.1,
                        );
                        return Ok(success_with_metrics(
                            &body,
                            attempt,
                            attempt_started.elapsed(),
                            upload_started.elapsed(),
                            firmware.len(),
                        ));
                    }
                    /* The old image is reachable again, so a new full-image
                     * attempt is safe immediately. */
                    break;
                }
            }
            if attempt < OTA_ATTEMPTS {
                thread::sleep(Duration::from_secs(attempt as u64));
            }
        }
        Err(format!(
            "OTA failed after {OTA_ATTEMPTS} bounded attempts:\n{}",
            failures.join("\n")
        ))
    })();
    let _ = fs::remove_file(&image_path);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_hotspot_targets_before_starting_curl() {
        let firmware = vec![0xe9; 64 * 1024];
        assert!(upload("127.0.0.1", "token", &firmware)
            .unwrap_err()
            .contains("restricted"));
    }

    #[test]
    fn rejects_tokens_that_could_inject_curl_config() {
        let firmware = vec![0xe9; 64 * 1024];
        assert!(upload("192.168.137.2", "bad\"\nurl=x", &firmware)
            .unwrap_err()
            .contains("token"));
    }

    #[test]
    fn ota_verification_requires_a_new_build_not_only_a_new_partition() {
        let previous = ("old-build".to_string(), "ota_0".to_string());
        let same_build_other_slot = ("old-build".to_string(), "ota_1".to_string());
        let new_build_same_slot = ("new-build".to_string(), "ota_0".to_string());

        assert!(!build_changed(Some(&previous), &same_build_other_slot));
        assert!(build_changed(Some(&previous), &new_build_same_slot));
        assert!(!build_changed(None, &new_build_same_slot));
    }
}

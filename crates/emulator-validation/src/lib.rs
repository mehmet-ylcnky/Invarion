//! Spec 01 Phase D: run the ledger protocol against a local AWS Emulator.
//!
//! The emulator is a child process on a free port with authentication and
//! telemetry off (R8.1). Its per-run CA is trusted through `SSL_CERT_FILE`,
//! which the caller must set before starting a multi-threaded runtime.

use std::fs::{self, File};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// A running emulator; killed when dropped.
pub struct Emulator {
    child: Child,
    pub port: u16,
    pub endpoint: String,
    /// This run's CA certificate.
    pub ca: PathBuf,
    pub log: PathBuf,
}

impl Emulator {
    /// Starts `aws-emulator` (or `$AWS_EMULATOR_BIN`) on a free port and waits
    /// until it has printed its port and written its CA certificate.
    pub fn start() -> Result<Self, String> {
        let bin = std::env::var("AWS_EMULATOR_BIN").unwrap_or_else(|_| "aws-emulator".into());
        let log = std::env::temp_dir().join(format!("emulator-validation-{}.log", std::process::id()));
        let out = File::create(&log).map_err(|e| format!("create {}: {e}", log.display()))?;
        let err = out.try_clone().map_err(|e| e.to_string())?;
        // stdout goes to a file, not a pipe, so the emulator never blocks on a full pipe.
        let mut child = Command::new(&bin)
            .args(["-p", "0", "-a", "off", "-t", "off", "--idle-timeout", "120"])
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .spawn()
            .map_err(|e| format!("cannot start {bin}: {e}"))?;

        let deadline = Instant::now() + Duration::from_secs(30);
        let port = loop {
            if let Some(port) = fs::read_to_string(&log).ok().as_deref().and_then(parse_port) {
                break port;
            }
            if let Ok(Some(status)) = child.try_wait() {
                return Err(format!("{bin} exited with {status}; see {}", log.display()));
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                return Err(format!("no port in {} after 30 s", log.display()));
            }
            sleep(Duration::from_millis(100));
        };
        let home = std::env::var("HOME").map_err(|_| "HOME is not set".to_string())?;
        let ca = PathBuf::from(home).join(format!(".aws/emulator/{port}/ca.pem"));
        while !ca.exists() {
            if Instant::now() > deadline {
                let _ = child.kill();
                return Err(format!("{} not written after 30 s", ca.display()));
            }
            sleep(Duration::from_millis(100));
        }
        Ok(Self { child, port, endpoint: format!("https://127.0.0.1:{port}"), ca, log })
    }
}

impl Drop for Emulator {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The first `"port": <n>` in the emulator's JSON-lines log. The log format is
/// not a stable interface; the port is the only thing read from it.
fn parse_port(log: &str) -> Option<u16> {
    log.lines().find_map(|line| {
        let rest = &line[line.find("\"port\"")? + "\"port\"".len()..];
        let digits: String = rest
            .trim_start_matches(|c: char| c == ':' || c.is_whitespace())
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        digits.parse().ok().filter(|p| *p != 0)
    })
}

/// SDK configuration for the emulator: its endpoint, any credentials (auth is
/// off), and a fixed Region. Requires `SSL_CERT_FILE` to point at `Emulator::ca`.
pub async fn sdk_config(emulator: &Emulator) -> aws_config::SdkConfig {
    let creds = aws_sdk_dynamodb::config::Credentials::new("test", "test", None, None, "emulator");
    aws_config::defaults(aws_config::BehaviorVersion::latest())
        .region(aws_config::Region::new("us-east-1"))
        .endpoint_url(&emulator.endpoint)
        .credentials_provider(creds)
        .load()
        .await
}

#[cfg(test)]
mod tests {
    use super::parse_port;

    #[test]
    fn port_is_read_from_a_json_line() {
        let log = "telemetry notice\n{\"msg\":\"listening\",\"address\":\"127.0.0.1\",\"port\": 41234}\n";
        assert_eq!(parse_port(log), Some(41234));
        assert_eq!(parse_port("{\"port\":0}"), None);
        assert_eq!(parse_port("no json here"), None);
    }
}

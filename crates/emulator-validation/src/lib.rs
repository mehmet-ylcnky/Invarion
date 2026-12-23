//! Spec 01 Phase D: run the ledger protocol against a local AWS Emulator.
//!
//! By default the emulator is a child process on a free port with authentication and
//! telemetry off (R8.1), or with `EMULATOR_ENDPOINT` an already running one. A started
//! emulator's per-run CA is trusted through `SSL_CERT_FILE`,
//! which the caller must set before starting a multi-threaded runtime.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

pub mod ledger;
pub mod llm;
pub mod partition;
pub mod strands_plugin;

/// For a test binary with its own `main`: connects to (or starts) the emulator,
/// trusts its CA, then builds the multi-threaded runtime. The order matters:
/// `SSL_CERT_FILE` is set while this is still the only thread.
pub fn setup() -> Result<(Emulator, tokio::runtime::Runtime), String> {
    let emu = Emulator::connect()?;
    if let Some(ca) = &emu.ca {
        // SAFETY: called from main before any other thread exists.
        unsafe { std::env::set_var("SSL_CERT_FILE", ca) };
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    Ok((emu, rt))
}

/// PASS/FAIL lines for a test binary; `exit_code()` fails if any check failed.
#[derive(Default)]
pub struct Checks {
    failures: usize,
}

impl Checks {
    pub fn check(&mut self, name: &str, result: Result<String, String>) {
        match result {
            Ok(detail) => println!("PASS {name}: {detail}"),
            Err(detail) => {
                self.failures += 1;
                println!("FAIL {name}: {detail}");
            }
        }
    }

    pub fn exit_code(&self, suite: &str) -> std::process::ExitCode {
        if self.failures == 0 {
            println!("{suite}: all checks passed");
            std::process::ExitCode::SUCCESS
        } else {
            println!("{suite}: {} check(s) failed", self.failures);
            std::process::ExitCode::FAILURE
        }
    }
}

/// An emulator to run against: either a child process this harness started
/// (stopped when dropped) or one already running at `$EMULATOR_ENDPOINT` (left running).
pub struct Emulator {
    child: Option<Child>,
    pub endpoint: String,
    /// This run's CA certificate; `None` for an external endpoint (trusted as configured, or plain HTTP).
    pub ca: Option<PathBuf>,
    pub log: Option<PathBuf>,
    /// Unique per run; names the table and client request tokens, so runs on a
    /// persistent emulator neither collide nor see each other's state.
    pub run_id: String,
}

fn new_run_id() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format!("{secs}-{}", std::process::id())
}

impl Emulator {
    /// Uses `$EMULATOR_ENDPOINT` if set, otherwise starts a fresh emulator (R8.1).
    /// Either way, returns only once the emulator's health route answers `ok`.
    pub fn connect() -> Result<Self, String> {
        match std::env::var("EMULATOR_ENDPOINT") {
            Ok(endpoint) if !endpoint.is_empty() => {
                wait_healthy(&endpoint, None, Instant::now() + Duration::from_secs(10))?;
                Ok(Self { child: None, endpoint, ca: None, log: None, run_id: new_run_id() })
            }
            _ => Self::start(),
        }
    }

    /// Starts `aws-emulator` (or `$AWS_EMULATOR_BIN`) on a free port and waits
    /// until it has logged its endpoint, written its CA certificate and answers
    /// its health route.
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
        let (endpoint, ca) = loop {
            if let Some(found) = fs::read_to_string(&log).ok().as_deref().and_then(parse_server_info) {
                break found;
            }
            if let Ok(Some(status)) = child.try_wait() {
                return Err(format!("{bin} exited with {status}; see {}", log.display()));
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                return Err(format!("no endpoint_url and ca_file in {} after 30 s", log.display()));
            }
            sleep(Duration::from_millis(100));
        };
        let ca = PathBuf::from(ca);
        while !ca.exists() {
            if Instant::now() > deadline {
                let _ = child.kill();
                return Err(format!("{} not written after 30 s", ca.display()));
            }
            sleep(Duration::from_millis(100));
        }
        if let Err(e) = wait_healthy(&endpoint, Some(&ca), deadline) {
            let _ = child.kill();
            return Err(e);
        }
        Ok(Self { child: Some(child), endpoint, ca: Some(ca), log: Some(log), run_id: new_run_id() })
    }

    /// The ledger table of this run.
    pub fn table(&self) -> String {
        format!("budget-ledger-{}", self.run_id)
    }
}

impl Drop for Emulator {
    /// SIGTERM first, so the emulator stops cleanly and deletes its per-run files
    /// (`config`, `ca.pem`); SIGKILL only if it is still running after 5 s.
    fn drop(&mut self) {
        let Some(child) = &mut self.child else { return };
        let _ = Command::new("kill").args(["-TERM", &child.id().to_string()]).status();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// `GET <endpoint>/__admin/health` returns `ok`. Uses `curl` (R11.2 allows no HTTP crate);
/// `ca` is the per-run certificate of an HTTPS endpoint.
pub fn is_healthy(endpoint: &str, ca: Option<&Path>) -> bool {
    let mut cmd = Command::new("curl");
    cmd.args(["-sf", "--max-time", "2"]);
    if let Some(ca) = ca {
        cmd.arg("--cacert").arg(ca);
    }
    cmd.arg(format!("{}/__admin/health", endpoint.trim_end_matches('/')));
    cmd.output().is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "ok")
}

fn wait_healthy(endpoint: &str, ca: Option<&Path>, deadline: Instant) -> Result<(), String> {
    while !is_healthy(endpoint, ca) {
        if Instant::now() > deadline {
            return Err(format!("{endpoint}/__admin/health did not return ok (is curl installed?)"));
        }
        sleep(Duration::from_millis(200));
    }
    Ok(())
}

/// `(endpoint_url, ca_file)` from the emulator's "server information" JSON
/// line. The log format is not a stable interface; only these two fields are read.
fn parse_server_info(log: &str) -> Option<(String, String)> {
    log.lines().find_map(|line| Some((json_str(line, "endpoint_url")?, json_str(line, "ca_file")?)))
}

/// The value of a string field `"key":"value"` in one JSON line (no escapes in value).
fn json_str(line: &str, key: &str) -> Option<String> {
    let start = line.find(&format!("\"{key}\":\""))? + key.len() + 4;
    let len = line[start..].find('"')?;
    Some(line[start..start + len].to_string()).filter(|v| !v.is_empty())
}

/// SDK configuration for the emulator: its endpoint, any credentials (auth is
/// off), and a fixed Region. For a started emulator, `SSL_CERT_FILE` must
/// point at `Emulator::ca`.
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
    use super::parse_server_info;

    #[test]
    fn endpoint_and_ca_are_read_from_the_server_information_line() {
        // Lines as aws-emulator 1.0.1302 writes them.
        let log = concat!(
            r#"{"timestamp":"2026-12-17T22:54:58.364228Z","level":"INFO","fields":{"message":"aws-emulator emulator starting"},"target":"aws_emulator"}"#, "\n",
            "This emulator collects usage and error telemetry: disabled\n",
            r#"{"timestamp":"2026-12-17T22:54:58.428766Z","level":"INFO","fields":{"message":"emulator server information","endpoint_url":"https://127.0.0.1:38140","health_check_url":"https://127.0.0.1:38140/__admin/health","config_file":"/home/u/.aws/emulator/38140/config","ca_file":"/home/u/.aws/emulator/38140/ca.pem"},"target":"aws_emulator_server"}"#, "\n",
        );
        assert_eq!(
            parse_server_info(log),
            Some(("https://127.0.0.1:38140".into(), "/home/u/.aws/emulator/38140/ca.pem".into()))
        );
        assert_eq!(parse_server_info("no json here\n"), None);
    }
}

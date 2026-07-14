use deepscrape_core::{CliError, IPage};
use std::sync::Arc;
use std::time::Duration;
use tracing::{debug, info, warn};

use crate::cdp::CdpPage;
use crate::daemon_client::DaemonClient;
use crate::page::DaemonPage;

const DEFAULT_PORT: u16 = 19925;
const READY_TIMEOUT: Duration = Duration::from_secs(10);
const READY_POLL_INTERVAL: Duration = Duration::from_millis(200);
const EXTENSION_INITIAL_WAIT: Duration = Duration::from_secs(5);
const EXTENSION_POLL_INTERVAL: Duration = Duration::from_millis(500);
const HEADLESS_STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
const HEADLESS_POLL_INTERVAL: Duration = Duration::from_millis(300);
const HEADLESS_DEBUGGING_PORT: u16 = 9222;

/// High-level bridge that manages the Daemon process and provides IPage instances.
/// The daemon runs as a detached background process with its own idle-shutdown lifecycle.
/// When the Chrome extension is unavailable, falls back to headless Chrome via CDP.
pub struct BrowserBridge {
    port: u16,
}

impl BrowserBridge {
    pub fn new(port: u16) -> Self {
        Self { port }
    }

    /// Create a bridge using the default port.
    pub fn default_port() -> Self {
        Self::new(DEFAULT_PORT)
    }

    /// Connect to the daemon, starting it if necessary, and return a trait-object page.
    /// Falls back to headless Chrome via CDP if the extension is not available.
    pub async fn connect(&mut self) -> Result<Arc<dyn IPage>, CliError> {
        match self.connect_daemon_page_inner().await {
            Ok(page) => Ok(page),
            Err(e) => {
                warn!(error = %e, "daemon/extension unavailable, falling back to headless Chrome");
                eprintln!("Extension unavailable, launching headless Chrome...");
                launch_headless().await
            }
        }
    }

    /// Connect and return a page. When the extension is available returns a DaemonPage;
    /// otherwise returns a CdpPage backed by headless Chrome.
    pub async fn connect_daemon_page(&mut self) -> Result<Arc<dyn IPage>, CliError> {
        self.connect_daemon_page_inner().await
    }

    async fn connect_daemon_page_inner(&mut self) -> Result<Arc<dyn IPage>, CliError> {
        let client = Arc::new(DaemonClient::new(self.port));

        // Step 1: Launch Chrome if not running
        if !is_chrome_running() {
            info!("Chrome not running, launching...");
            eprintln!("Launching Chrome...");
            launch_chrome();
            tokio::time::sleep(Duration::from_secs(3)).await;
        }

        // Step 2: Ensure daemon is running
        if client.is_running().await {
            debug!(port = self.port, "daemon already running, reusing");
        } else {
            info!(port = self.port, "daemon not running, spawning");
            self.spawn_daemon().await?;
            self.wait_for_ready(&client).await?;
        }

        // Step 3: Wait up to 5s for extension to connect
        if self.poll_extension(&client, EXTENSION_INITIAL_WAIT, false).await {
            return Ok(Arc::new(DaemonPage::new(client, "default")));
        }

        // Step 4: Extension not connected — try to wake up Chrome
        info!("Extension not connected after 5s, attempting to wake up Chrome");
        eprintln!("Waking up Chrome extension...");
        wake_chrome();

        // Step 5: Wait another 5s for extension
        if self.poll_extension(&client, EXTENSION_INITIAL_WAIT, true).await {
            return Ok(Arc::new(DaemonPage::new(client, "default")));
        }

        // Step 6: Extension not available — fall through to caller for headless fallback
        warn!("Chrome extension not connected");
        Err(CliError::BrowserConnect {
            message: "Chrome extension not connected".into(),
            suggestions: vec![
                "Make sure the OpenCLI Chrome extension is installed and enabled".into(),
                "Try opening a new Chrome window manually".into(),
                format!("The daemon is listening on port {}", self.port),
            ],
            source: None,
        })
    }

    async fn spawn_daemon(&mut self) -> Result<(), CliError> {
        let exe = std::env::current_exe().map_err(|e| {
            CliError::browser_connect(format!("Cannot determine current executable: {e}"))
        })?;

        let child = tokio::process::Command::new(exe)
            .arg("--daemon")
            .arg("--port")
            .arg(self.port.to_string())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| CliError::browser_connect(format!("Failed to spawn daemon: {e}")))?;

        info!(port = self.port, pid = ?child.id(), "daemon process spawned (detached)");
        std::mem::forget(child);
        Ok(())
    }

    async fn poll_extension(
        &self,
        client: &DaemonClient,
        timeout: Duration,
        show_progress: bool,
    ) -> bool {
        let start = tokio::time::Instant::now();
        let deadline = start + timeout;
        let mut printed = false;

        while tokio::time::Instant::now() < deadline {
            if client.is_extension_connected().await {
                if printed {
                    eprintln!();
                }
                info!("Chrome extension connected");
                return true;
            }

            if show_progress {
                let elapsed = start.elapsed().as_secs();
                if elapsed >= 1 && !printed {
                    eprint!("Waiting for Chrome extension to connect");
                    printed = true;
                } else if printed && elapsed % 3 == 0 {
                    eprint!(".");
                }
            }

            tokio::time::sleep(EXTENSION_POLL_INTERVAL).await;
        }

        if printed {
            eprintln!();
        }
        false
    }

    async fn wait_for_ready(&self, client: &DaemonClient) -> Result<(), CliError> {
        let deadline = tokio::time::Instant::now() + READY_TIMEOUT;

        while tokio::time::Instant::now() < deadline {
            if client.is_running().await {
                info!("daemon is ready");
                return Ok(());
            }
            tokio::time::sleep(READY_POLL_INTERVAL).await;
        }

        Err(CliError::timeout(format!(
            "Daemon did not become ready within {}s",
            READY_TIMEOUT.as_secs()
        )))
    }
}

/// Launch a headless Chrome instance and connect via CDP.
/// Returns a trait-object page that works without any Chrome extension.
pub async fn launch_headless() -> Result<Arc<dyn IPage>, CliError> {
    kill_stale_headless();

    let chrome_exe = find_chrome_exe()
        .ok_or_else(|| CliError::browser_connect("Chrome not found on this system"))?;

    info!(exe = %chrome_exe, "launching headless Chrome");

    let mut args = vec![
        "--headless=new".to_string(),
        format!("--remote-debugging-port={HEADLESS_DEBUGGING_PORT}"),
        "--no-first-run".to_string(),
        "--disable-gpu".to_string(),
    ];

    if cfg!(target_os = "linux") {
        args.push("--no-sandbox".to_string());
        args.push("--disable-dev-shm-usage".to_string());
    }

    tokio::process::Command::new(&chrome_exe)
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| CliError::browser_connect(format!("Failed to launch headless Chrome: {e}")))?;

    let ws_url = wait_for_headless_cdp().await?;
    debug!(url = %ws_url, "headless Chrome CDP endpoint ready");

    let cdp = CdpPage::connect(&ws_url).await?;
    info!("connected to headless Chrome via CDP");
    Ok(Arc::new(cdp))
}

fn find_chrome_exe() -> Option<String> {
    if cfg!(target_os = "macos") {
        let path = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
        if std::path::Path::new(path).exists() {
            return Some(path.to_string());
        }
    } else if cfg!(target_os = "windows") {
        let candidates = [
            "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
            "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe",
        ];
        if let Ok(home) = std::env::var("USERPROFILE") {
            let user_path =
                format!("{home}\\AppData\\Local\\Google\\Chrome\\Application\\chrome.exe");
            if std::path::Path::new(&user_path).exists() {
                return Some(user_path);
            }
        }
        for p in candidates {
            if std::path::Path::new(p).exists() {
                return Some(p.to_string());
            }
        }
    } else {
        let candidates = [
            "/usr/bin/google-chrome",
            "/usr/bin/google-chrome-stable",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/snap/bin/chromium",
        ];
        for p in candidates {
            if std::path::Path::new(p).exists() {
                return Some(p.to_string());
            }
        }
    }
    None
}

fn kill_stale_headless() {
    let result = if cfg!(target_os = "windows") {
        std::process::Command::new("taskkill")
            .args(["/F", "/IM", "chrome.exe", "/T"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
    } else {
        std::process::Command::new("pkill")
            .args(["-f", &format!("--remote-debugging-port={HEADLESS_DEBUGGING_PORT}")])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
    };

    match result {
        Ok(s) if s.success() => debug!("killed stale headless Chrome"),
        _ => debug!("no stale headless Chrome to kill"),
    }
}

async fn wait_for_headless_cdp() -> Result<String, CliError> {
    let url = format!("http://127.0.0.1:{HEADLESS_DEBUGGING_PORT}/json");
    let deadline = tokio::time::Instant::now() + HEADLESS_STARTUP_TIMEOUT;

    while tokio::time::Instant::now() < deadline {
        match reqwest::get(&url).await {
            Ok(resp) => {
                if let Ok(pages) = resp.json::<Vec<serde_json::Value>>().await {
                    for page in &pages {
                        if page.get("type").and_then(|v| v.as_str()) == Some("page") {
                            if let Some(ws) =
                                page.get("webSocketDebuggerUrl").and_then(|v| v.as_str())
                            {
                                return Ok(ws.to_string());
                            }
                        }
                    }
                }
            }
            Err(_) => {}
        }
        tokio::time::sleep(HEADLESS_POLL_INTERVAL).await;
    }

    Err(CliError::timeout(format!(
        "Headless Chrome did not become ready within {}s",
        HEADLESS_STARTUP_TIMEOUT.as_secs()
    )))
}

fn is_chrome_running() -> bool {
    if cfg!(target_os = "macos") {
        std::process::Command::new("pgrep")
            .args(["-x", "Google Chrome"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    } else if cfg!(target_os = "windows") {
        std::process::Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq chrome.exe", "/NH"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains("chrome.exe"))
            .unwrap_or(false)
    } else {
        std::process::Command::new("pgrep")
            .args(["-x", "chrome|chromium"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

fn wake_chrome() {
    let result = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
            .args(["-a", "Google Chrome", "about:blank"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
    } else if cfg!(target_os = "windows") {
        std::process::Command::new("cmd")
            .args(["/C", "start", "chrome", "about:blank"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
    } else {
        std::process::Command::new("xdg-open")
            .arg("about:blank")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
    };

    match result {
        Ok(_) => debug!("Opened Chrome window to wake extension"),
        Err(e) => debug!("Failed to open Chrome window: {e}"),
    }
}

fn launch_chrome() {
    let result = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
            .args(["-a", "Google Chrome", "--args", "--remote-debugging-port=9222"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
    } else if cfg!(target_os = "windows") {
        let chrome_paths = [
            "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
            "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe",
            &format!(
                "{}\\AppData\\Local\\Google\\Chrome\\Application\\chrome.exe",
                std::env::var("USERPROFILE").unwrap_or_default()
            ),
        ];

        let chrome_exe = chrome_paths
            .iter()
            .find(|p| std::path::Path::new(p).exists());

        match chrome_exe {
            Some(path) => std::process::Command::new(path)
                .args(["--remote-debugging-port=9222", "about:blank"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn(),
            None => std::process::Command::new("chrome")
                .args(["--remote-debugging-port=9222", "about:blank"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn(),
        }
    } else {
        let chrome_paths = [
            "/usr/bin/google-chrome",
            "/usr/bin/google-chrome-stable",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
        ];

        let chrome_exe = chrome_paths
            .iter()
            .find(|p| std::path::Path::new(p).exists());

        match chrome_exe {
            Some(path) => std::process::Command::new(path)
                .args(["--remote-debugging-port=9222", "about:blank"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn(),
            None => std::process::Command::new("xdg-open")
                .arg("google-chrome")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn(),
        }
    };

    match result {
        Ok(_) => debug!("Chrome launched with remote debugging"),
        Err(e) => debug!("Failed to launch Chrome: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bridge_construction() {
        let bridge = BrowserBridge::new(19925);
        assert_eq!(bridge.port, 19925);
    }

    #[test]
    fn test_bridge_default_port() {
        let bridge = BrowserBridge::default_port();
        assert_eq!(bridge.port, DEFAULT_PORT);
    }

    #[test]
    fn test_find_chrome_exe() {
        let _ = find_chrome_exe();
    }
}

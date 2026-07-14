use deepscrape_browser::CdpPage;
use deepscrape_core::IPage;
use htmd::HtmlToMarkdown;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, Copy)]
pub enum Format {
    Markdown,
    Text,
    Html,
    Json,
}

impl Format {
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "markdown" | "md" => Some(Self::Markdown),
            "text" | "txt" | "plain" => Some(Self::Text),
            "html" => Some(Self::Html),
            "json" => Some(Self::Json),
            _ => None,
        }
    }
}

/// Check if a port is in use
fn is_port_in_use(port: u16) -> bool {
    std::net::TcpStream::connect(format!("127.0.0.1:{}", port)).is_ok()
}

/// Launch Chrome with remote debugging on the given port
fn launch_chrome_with_cdp(port: u16) {
    let user_profile = std::env::var("USERPROFILE").unwrap_or_default();
    let chrome_paths: Vec<String> = if cfg!(target_os = "windows") {
        vec![
            "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe".to_string(),
            "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe".to_string(),
            format!("{}\\AppData\\Local\\Google\\Chrome\\Application\\chrome.exe", user_profile),
        ]
    } else if cfg!(target_os = "macos") {
        vec![
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome".to_string(),
        ]
    } else {
        vec![
            "/usr/bin/google-chrome".to_string(),
            "/usr/bin/google-chrome-stable".to_string(),
            "/usr/bin/chromium".to_string(),
            "/usr/bin/chromium-browser".to_string(),
        ]
    };

    let chrome_exe = chrome_paths.iter().find(|p| std::path::Path::new(p).exists());

    match chrome_exe {
        Some(path) => {
            eprintln!("Launching Chrome with remote debugging on port {}...", port);
            let _ = std::process::Command::new(path)
                .args([&format!("--remote-debugging-port={}", port), "about:blank"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        }
        None => {
            eprintln!("Chrome not found. Please install Chrome or set CHROME_PATH environment variable.");
        }
    }
}

/// Get the CDP WebSocket URL from Chrome's JSON endpoint
async fn get_cdp_ws_url(port: u16) -> Result<String, String> {
    let url = format!("http://127.0.0.1:{}/json/version", port);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {e}"))?;
    
    let resp = client.get(&url).send().await
        .map_err(|e| format!("Cannot connect to Chrome CDP on port {port}: {e}"))?;
    
    let body: serde_json::Value = resp.json().await
        .map_err(|e| format!("Failed to parse CDP response: {e}"))?;
    
    body.get("webSocketDebuggerUrl")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| "No webSocketDebuggerUrl in CDP response".to_string())
}

pub async fn run(url: &str, format: Format, output_path: Option<&str>) -> Result<(), String> {
    let cdp_port = 9222;
    
    // Step 1: Check if Chrome is running with CDP, if not launch it
    if !is_port_in_use(cdp_port) {
        launch_chrome_with_cdp(cdp_port);
        // Wait for Chrome to start
        for i in 0..10 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if is_port_in_use(cdp_port) {
                eprintln!("Chrome is ready.");
                break;
            }
            if i == 9 {
                return Err("Chrome failed to start with remote debugging".to_string());
            }
        }
    }
    
    // Step 2: Get CDP WebSocket URL
    let ws_url = get_cdp_ws_url(cdp_port).await?;
    
    // Step 3: Connect via CDP
    let page = CdpPage::connect(&ws_url).await
        .map_err(|e| format!("Failed to connect to Chrome: {e}"))?;
    
    // Step 4: Navigate to URL
    eprintln!("Navigating to {}...", url);
    page.goto(url, None).await
        .map_err(|e| format!("Failed to navigate: {e}"))?;
    
    // Wait for page to load
    tokio::time::sleep(Duration::from_secs(2)).await;
    
    // Step 5: Extract article content using Readability
    let js = r#"
    (function() {
        // Simple Readability-like extraction
        const article = document.querySelector('article') || 
                       document.querySelector('[role="main"]') ||
                       document.querySelector('main') ||
                       document.querySelector('.post-content') ||
                       document.querySelector('.article-content') ||
                       document.querySelector('.entry-content');
        
        if (article) {
            return {
                title: document.title || '',
                content: article.innerHTML,
                textContent: article.textContent || '',
                url: window.location.href
            };
        }
        
        // Fallback: get body content
        return {
            title: document.title || '',
            content: document.body.innerHTML,
            textContent: document.body.textContent || '',
            url: window.location.href
        };
    })();
    "#;
    
    let result = page.evaluate(js).await
        .map_err(|e| format!("Failed to extract content: {e}"))?;
    
    // Parse the result
    let title = result.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let content = result.get("content").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let text_content = result.get("textContent").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let page_url = result.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
    
    // Create a simple ReadArticle-like struct
    let article = ReadArticle {
        title,
        content,
        text_content,
        url: page_url,
        byline: None,
        site_name: None,
        published_time: None,
    };
    
    let rendered = render(&article, format)?;
    
    match output_path {
        Some(path) => {
            std::fs::write(Path::new(path), rendered.as_bytes())
                .map_err(|e| format!("Failed to write output file: {e}"))?;
            eprintln!("Saved to {path}");
        }
        None => {
            print!("{}", rendered);
            if !rendered.ends_with('\n') {
                println!();
            }
        }
    }
    Ok(())
}

#[derive(serde::Serialize)]
struct ReadArticle {
    title: String,
    content: String,
    text_content: String,
    url: String,
    byline: Option<String>,
    site_name: Option<String>,
    published_time: Option<String>,
}

fn render(article: &ReadArticle, format: Format) -> Result<String, String> {
    match format {
        Format::Json => serde_json::to_string_pretty(article)
            .map_err(|e| format!("Failed to serialize article: {e}")),
        Format::Html => Ok(article.content.clone()),
        Format::Text => Ok(render_text(article)),
        Format::Markdown => render_markdown(article),
    }
}

fn render_text(article: &ReadArticle) -> String {
    let mut out = String::new();
    if !article.title.is_empty() {
        out.push_str(&article.title);
        out.push_str("\n\n");
    }
    if let Some(byline) = article.byline.as_deref().filter(|s| !s.is_empty()) {
        out.push_str(byline);
        out.push_str("\n\n");
    }
    out.push_str(article.text_content.trim());
    out
}

fn render_markdown(article: &ReadArticle) -> Result<String, String> {
    let converter = HtmlToMarkdown::builder()
        .skip_tags(vec!["script", "style", "noscript"])
        .build();
    let body = converter
        .convert(&article.content)
        .map_err(|e| format!("HTML to Markdown conversion failed: {e}"))?;

    let mut out = String::new();
    if !article.title.is_empty() {
        out.push_str("# ");
        out.push_str(&article.title);
        out.push_str("\n\n");
    }
    // Metadata block
    let mut meta_lines: Vec<String> = Vec::new();
    if let Some(byline) = article.byline.as_deref().filter(|s| !s.is_empty()) {
        meta_lines.push(format!("**By:** {byline}"));
    }
    if let Some(site) = article.site_name.as_deref().filter(|s| !s.is_empty()) {
        meta_lines.push(format!("**Site:** {site}"));
    }
    if let Some(published) = article.published_time.as_deref().filter(|s| !s.is_empty()) {
        meta_lines.push(format!("**Published:** {published}"));
    }
    if !article.url.is_empty() {
        meta_lines.push(format!("**URL:** <{}>", article.url));
    }
    if !meta_lines.is_empty() {
        out.push_str(&meta_lines.join("  \n"));
        out.push_str("\n\n---\n\n");
    }

    out.push_str(body.trim());
    out.push('\n');
    Ok(out)
}

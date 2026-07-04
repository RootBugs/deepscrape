//! File downloading utilities for scraping assets and documents.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Semaphore;
use tracing::{info, warn, error};
use reqwest::Client;
use sha2::{Sha256, Digest};
use chrono::Utc;

/// Configuration for the downloader
#[derive(Debug, Clone)]
pub struct DownloadConfig {
    /// Directory to save downloaded files
    pub output_dir: PathBuf,
    /// Maximum concurrent downloads
    pub max_concurrent: usize,
    /// Maximum file size in bytes (None = no limit)
    pub max_file_size: Option<u64>,
    /// Allowed MIME types (empty = all allowed)
    pub allowed_mime_types: Vec<String>,
    /// Whether to overwrite existing files
    pub overwrite: bool,
    /// File name pattern: "original", "hash", "timestamp"
    pub naming: NamingStrategy,
}

#[derive(Debug, Clone)]
pub enum NamingStrategy {
    Original,
    Hash,
    Timestamp,
}

impl Default for DownloadConfig {
    fn default() -> Self {
        Self {
            output_dir: PathBuf::from("downloads"),
            max_concurrent: 5,
            max_file_size: None,
            allowed_mime_types: vec![],
            overwrite: false,
            naming: NamingStrategy::Original,
        }
    }
}

/// A downloaded file with metadata
#[derive(Debug, Clone, serde::Serialize)]
pub struct DownloadedFile {
    pub url: String,
    pub file_path: PathBuf,
    pub mime_type: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub downloaded_at: String,
}

/// Manages concurrent file downloads
#[derive(Debug)]
pub struct Downloader {
    client: Client,
    config: DownloadConfig,
    semaphore: Arc<Semaphore>,
}

impl Downloader {
    pub fn new(config: DownloadConfig) -> Self {
        let client = Client::builder()
            .user_agent("deepscrape/0.3.8")
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .expect("Failed to create HTTP client");

        let semaphore = Arc::new(Semaphore::new(config.max_concurrent));

        Self {
            client,
            config,
            semaphore,
        }
    }

    /// Download a single file from a URL
    pub async fn download(&self, url: &str) -> Result<DownloadedFile, anyhow::Error> {
        let _permit = self.semaphore.acquire().await?;

        info!("Downloading: {}", url);

        let response = self.client.get(url).send().await?;
        
        if !response.status().is_success() {
            anyhow::bail!("HTTP {} downloading {}", response.status(), url);
        }

        // Get content type
        let mime_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_string();

        // Check allowed MIME types
        if !self.config.allowed_mime_types.is_empty() {
            if !self.config.allowed_mime_types.iter().any(|t| mime_type.starts_with(t)) {
                anyhow::bail!("MIME type '{}' not in allowed list", mime_type);
            }
        }

        // Get content length
        let content_length = response
            .content_length()
            .unwrap_or(0);

        // Check max file size
        if let Some(max_size) = self.config.max_file_size {
            if content_length > max_size {
                anyhow::bail!("File too large: {} bytes (max: {})", content_length, max_size);
            }
        }

        // Download the body
        let bytes = response.bytes().await?;

        // Compute SHA256
        let hash = {
            let mut hasher = Sha256::new();
            hasher.update(&bytes);
            format!("{:x}", hasher.finalize())
        };

        // Determine file path
        let file_path = self.resolve_path(url, &mime_type, &hash);
        
        // Create directory if needed
        if let Some(parent) = file_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        // Write file
        if !file_path.exists() || self.config.overwrite {
            tokio::fs::write(&file_path, &bytes).await?;
            info!("Saved: {:?} ({} bytes)", file_path, bytes.len());
        } else {
            info!("Skipped (exists): {:?}", file_path);
        }

        Ok(DownloadedFile {
            url: url.to_string(),
            file_path: file_path.clone(),
            mime_type,
            size_bytes: bytes.len() as u64,
            sha256: hash,
            downloaded_at: Utc::now().to_rfc3339(),
        })
    }

    /// Download multiple files concurrently
    pub async fn download_many(&self, urls: &[String]) -> Vec<Result<DownloadedFile, anyhow::Error>> {
        let futures: Vec<_> = urls.iter().map(|url| self.download(url)).collect();
        futures::future::join_all(futures).await
    }

    /// Resolve the file path for a download
    fn resolve_path(&self, url: &str, mime_type: &str, hash: &str) -> PathBuf {
        match self.config.naming {
            NamingStrategy::Original => {
                // Extract filename from URL
                let url_path = url.split('?').next().unwrap_or(url);
                let filename = url_path
                    .rsplit('/')
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("file");

                let ext = Path::new(filename)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| format!(".{}", e))
                    .unwrap_or_else(|| Self::mime_to_extension(&mime_type));

                let name = Path::new(filename)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("file");

                self.config.output_dir.join(format!("{}{}", name, ext))
            }
            NamingStrategy::Hash => {
                let ext = Self::mime_to_extension(&mime_type);
                self.config.output_dir.join(format!("{}{}", &hash[..16], ext))
            }
            NamingStrategy::Timestamp => {
                let ext = Self::mime_to_extension(&mime_type);
                let ts = Utc::now().format("%Y%m%d_%H%M%S_%3f");
                self.config.output_dir.join(format!("{}{}", ts, ext))
            }
        }
    }

    /// Map MIME type to file extension
    fn mime_to_extension(mime: &str) -> String {
        match mime {
            "application/pdf" => ".pdf".to_string(),
            "image/jpeg" => ".jpg".to_string(),
            "image/png" => ".png".to_string(),
            "image/gif" => ".gif".to_string(),
            "image/webp" => ".webp".to_string(),
            "image/svg+xml" => ".svg".to_string(),
            "text/html" => ".html".to_string(),
            "text/plain" => ".txt".to_string(),
            "application/json" => ".json".to_string(),
            "application/zip" => ".zip".to_string(),
            "application/xml" => ".xml".to_string(),
            "text/csv" => ".csv".to_string(),
            _ => {
                // Try mime_guess
                if let Ok(parsed) = mime.parse::<mime_guess::mime::Mime>() {
                    mime_guess::get_mime_extensions(&parsed)
                        .and_then(|exts| exts.first())
                        .map(|e| format!(".{}", e))
                        .unwrap_or_else(|| ".bin".to_string())
                } else {
                    ".bin".to_string()
                }
            }
        }
    }

    pub fn config(&self) -> &DownloadConfig {
        &self.config
    }
}

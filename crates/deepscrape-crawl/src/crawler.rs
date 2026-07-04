//! Core crawler engine for deep, multi-page scraping with file extraction.

use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;
use tracing::info;
use tracing::debug;
use url::Url;
use futures::future::join_all;
use scraper::Html;
use scraper::Selector;
use serde::Serialize;

use crate::frontier::Frontier;
use crate::download::Downloader;
use crate::download::DownloadConfig;
use crate::download::DownloadedFile;
use crate::extract::FileExtractor;
use crate::extract::ExtractedFile;
use crate::extract::ExtractionFormat;
use crate::policy::CrawlPolicy;
use crate::sitemap::SitemapParser;

#[derive(Debug, Clone)]
pub struct CrawlConfig {
    pub max_depth: u32,
    pub max_pages: Option<usize>,
    pub concurrency: usize,
    pub same_domain: bool,
    pub download_files: bool,
    pub download_dir: String,
    pub file_extensions: Vec<String>,
    pub extract_files: bool,
    pub output_format: String,
    pub use_sitemap: bool,
    pub content_selector: Option<String>,
    pub include_patterns: Vec<String>,
    pub exclude_patterns: Vec<String>,
    pub timeout_secs: u64,
    pub politeness: String,
}

impl Default for CrawlConfig {
    fn default() -> Self {
        Self {
            max_depth: 2,
            max_pages: None,
            concurrency: 5,
            same_domain: true,
            download_files: false,
            download_dir: "downloads".to_string(),
            file_extensions: vec!["pdf".into(), "jpg".into(), "png".into()],
            extract_files: false,
            output_format: "markdown".to_string(),
            use_sitemap: false,
            content_selector: None,
            include_patterns: vec![],
            exclude_patterns: vec![],
            timeout_secs: 30,
            politeness: "polite".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CrawledPage {
    pub url: String,
    pub depth: u32,
    pub title: Option<String>,
    pub text: String,
    pub markdown: String,
    pub links: Vec<String>,
    pub files: Vec<String>,
    pub status_code: Option<u16>,
    pub content_type: Option<String>,
    pub crawl_time_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CrawlResult {
    pub start_url: String,
    pub total_pages: usize,
    pub total_files: usize,
    pub total_links: usize,
    pub crawl_duration_ms: u64,
    pub pages: Vec<CrawledPage>,
    pub downloaded_files: Vec<DownloadedFile>,
    pub extracted_files: Vec<ExtractedFile>,
    pub errors: Vec<String>,
}

pub struct Crawler {
    config: CrawlConfig,
    client: reqwest::Client,
    policy: std::sync::Mutex<CrawlPolicy>,
    semaphore: Arc<Semaphore>,
}

impl Crawler {
    pub fn new(config: CrawlConfig) -> Self {
        let policy = match config.politeness.as_str() {
            "aggressive" => CrawlPolicy::aggressive(),
            "fast" => CrawlPolicy::fast(),
            _ => CrawlPolicy::polite(),
        };

        let client = reqwest::Client::builder()
            .user_agent("deepscrape/0.3.8")
            .timeout(Duration::from_secs(config.timeout_secs))
            .danger_accept_invalid_certs(false)
            .build()
            .expect("Failed to create HTTP client");

        let semaphore = Arc::new(Semaphore::new(config.concurrency));

        Self {
            config,
            client,
            policy: std::sync::Mutex::new(policy),
            semaphore,
        }
    }

    pub async fn crawl(&self, start_url: &str) -> Result<CrawlResult, anyhow::Error> {
        let start = std::time::Instant::now();
        let mut result = CrawlResult {
            start_url: start_url.to_string(),
            total_pages: 0,
            total_files: 0,
            total_links: 0,
            crawl_duration_ms: 0,
            pages: Vec::new(),
            downloaded_files: Vec::new(),
            extracted_files: Vec::new(),
            errors: Vec::new(),
        };

        let base_url = Url::parse(start_url)?;
        let domain = base_url.host_str().unwrap_or("").to_string();

        let mut frontier = Frontier::new(self.config.max_depth);
        frontier.set_domain(&domain);
        if let Some(max) = self.config.max_pages {
            frontier = frontier.with_max_urls(max);
        }
        frontier = frontier.with_same_domain(self.config.same_domain);
        frontier.enqueue(base_url.clone(), 0, None);

        if self.config.use_sitemap {
            let parser = SitemapParser::new();
            match parser.from_website(start_url).await {
                Ok(entries) => {
                    info!("Found {} URLs from sitemap", entries.len());
                    for entry in entries {
                        frontier.enqueue(entry.url, 1, Some(base_url.clone()));
                    }
                }
                Err(e) => {
                    info!("No sitemap found: {}", e);
                }
            }
        }

        if self.config.politeness != "aggressive" {
            if let Err(e) = self.policy.lock().unwrap().fetch_robots(&domain, &self.client).await {
                debug!("Failed to fetch robots.txt: {}", e);
            }
        }

        let mut handles = Vec::new();

        while !frontier.is_empty() {
            let batch: Vec<_> = (0..self.config.concurrency)
                .filter_map(|_| frontier.dequeue())
                .collect();

            if batch.is_empty() {
                break;
            }

            for entry in batch {
                let client = self.client.clone();
                let config = self.config.clone();
                let semaphore = self.semaphore.clone();

                handles.push(tokio::spawn(async move {
                    let _permit = semaphore.acquire_owned().await.unwrap();
                    Self::crawl_page(&client, &config, &entry.url, entry.depth).await
                }));
            }

            let results = join_all(handles.drain(..)).await;
            for res in results {
                match res {
                    Ok(Ok(page)) => {
                        for link in &page.links {
                            if let Ok(url) = Url::parse(link) {
                                frontier.enqueue(url, page.depth + 1, Some(Url::parse(&page.url).unwrap()));
                            }
                        }

                        if self.config.download_files {
                            let download_config = DownloadConfig {
                                output_dir: std::path::PathBuf::from(&self.config.download_dir),
                                max_concurrent: 3,
                                ..Default::default()
                            };
                            let downloader = Downloader::new(download_config);
                            let file_urls: Vec<String> = page.files.clone();
                            for file_result in downloader.download_many(&file_urls).await {
                                match file_result {
                                    Ok(file) => {
                                        result.downloaded_files.push(file);
                                    }
                                    Err(e) => {
                                        result.errors.push(format!("Download error: {}", e));
                                    }
                                }
                            }
                        }

                        result.pages.push(page);
                    }
                    Ok(Err(e)) => {
                        result.errors.push(e.to_string());
                    }
                    Err(e) => {
                        result.errors.push(format!("Task error: {}", e));
                    }
                }
            }
        }

        if self.config.extract_files {
            let extractor = FileExtractor::new()
                .with_format(if self.config.output_format == "json" {
                    ExtractionFormat::Json
                } else {
                    ExtractionFormat::default()
                });

            for file in &result.downloaded_files {
                match extractor.extract(&file.file_path.to_string_lossy()).await {
                    Ok(extracted) => {
                        result.extracted_files.push(extracted);
                    }
                    Err(e) => {
                        result.errors.push(format!("Extraction error: {}", e));
                    }
                }
            }
        }

        result.total_pages = result.pages.len();
        result.total_files = result.downloaded_files.len();
        result.total_links = result.pages.iter().map(|p| p.links.len()).sum();
        result.crawl_duration_ms = start.elapsed().as_millis() as u64;

        Ok(result)
    }

    async fn crawl_page(
        client: &reqwest::Client,
        config: &CrawlConfig,
        url: &Url,
        depth: u32,
    ) -> Result<CrawledPage, anyhow::Error> {
        let start = std::time::Instant::now();
        let url_str = url.as_str().to_string();

        debug!("Crawling (depth={}): {}", depth, url_str);

        let response = client.get(url.as_str()).send().await?;
        let status_code = response.status().as_u16();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        let html = response.text().await?;
        let document = Html::parse_document(&html);

        let title_sel = Selector::parse("title").unwrap();
        let title = document
            .select(&title_sel)
            .next()
            .map(|el| el.text().collect::<String>().trim().to_string());

        let text = if let Some(ref selector_str) = config.content_selector {
            if let Ok(selector) = Selector::parse(selector_str) {
                document
                    .select(&selector)
                    .flat_map(|el| el.text())
                    .collect::<Vec<_>>()
                    .join(" ")
            } else {
                document.root_element().text().collect::<Vec<_>>().join(" ")
            }
        } else {
            document.root_element().text().collect::<Vec<_>>().join(" ")
        };

        let markdown = html2text::from_read(html.as_bytes(), usize::MAX);

        let link_sel = Selector::parse("a[href]").unwrap();
        let links: Vec<String> = document
            .select(&link_sel)
            .filter_map(|el| el.value().attr("href"))
            .filter(|href| !href.starts_with('#') && !href.starts_with("javascript:"))
            .map(|href| {
                url.join(href)
                    .map(|u| u.as_str().to_string())
                    .unwrap_or_else(|_| href.to_string())
            })
            .filter(|href| {
                let mut include = config.include_patterns.is_empty();
                for pattern in &config.include_patterns {
                    if href.contains(pattern) {
                        include = true;
                        break;
                    }
                }
                for pattern in &config.exclude_patterns {
                    if href.contains(pattern) {
                        return false;
                    }
                }
                include
            })
            .collect();

        let img_sel = Selector::parse("img[src]").unwrap();
        let mut files: Vec<String> = Vec::new();
        for img in document.select(&img_sel) {
            if let Some(src) = img.value().attr("src") {
                if let Ok(full_url) = url.join(src) {
                    let ext = full_url.path().rsplit('.').next().unwrap_or("");
                    if config.file_extensions.is_empty() || config.file_extensions.contains(&ext.to_lowercase()) {
                        files.push(full_url.as_str().to_string());
                    }
                }
            }
        }

        let file_link_sel = Selector::parse("a[href]").unwrap();
        for a in document.select(&file_link_sel) {
            if let Some(href) = a.value().attr("href") {
                if let Ok(full_url) = url.join(href) {
                    let ext = full_url.path().rsplit('.').next().unwrap_or("");
                    if config.file_extensions.contains(&ext.to_lowercase()) {
                        files.push(full_url.as_str().to_string());
                    }
                }
            }
        }

        Ok(CrawledPage {
            url: url_str,
            depth,
            title,
            text: text.trim().to_string(),
            markdown: markdown.trim().to_string(),
            links,
            files,
            status_code: Some(status_code),
            content_type,
            crawl_time_ms: start.elapsed().as_millis() as u64,
        })
    }

    pub async fn crawl_many(&self, urls: &[String]) -> Vec<Result<CrawlResult, anyhow::Error>> {
        let futures: Vec<_> = urls.iter().map(|url| self.crawl(url)).collect();
        futures::future::join_all(futures).await
    }
}

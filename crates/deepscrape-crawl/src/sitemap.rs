//! Sitemap parser for discovering URLs to crawl.

use std::str::FromStr;
use url::Url;

/// A single entry from a sitemap
#[derive(Debug, Clone, serde::Serialize)]
pub struct SitemapEntry {
    pub url: Url,
    pub last_modified: Option<String>,
    pub change_frequency: Option<String>,
    pub priority: Option<f32>,
}

/// Parser for XML sitemaps (sitemap.xml, sitemapindex)
pub struct SitemapParser {
    client: reqwest::Client,
    max_entries: Option<usize>,
}

impl SitemapParser {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent("deepscrape/0.3.8")
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("Failed to create HTTP client");
        
        Self {
            client,
            max_entries: None,
        }
    }

    pub fn with_max_entries(mut self, max: usize) -> Self {
        self.max_entries = Some(max);
        self
    }

    /// Parse a sitemap from a URL
    pub async fn parse(&self, sitemap_url: &str) -> Result<Vec<SitemapEntry>, anyhow::Error> {
        let mut all_entries = Vec::new();
        let mut queue = std::collections::VecDeque::new();
        queue.push_back(sitemap_url.to_string());

        while let Some(url) = queue.pop_front() {
            if let Some(max) = self.max_entries {
                if all_entries.len() >= max {
                    break;
                }
            }

            let response = match self.client.get(&url).send().await {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!("Failed to fetch sitemap {}: {}", url, e);
                    continue;
                }
            };

            if !response.status().is_success() {
                tracing::warn!("HTTP {} fetching sitemap {}", response.status(), url);
                continue;
            }

            let body = match response.text().await {
                Ok(b) => b,
                Err(e) => {
                    tracing::warn!("Failed to read sitemap body {}: {}", url, e);
                    continue;
                }
            };

            // Collect child sitemap URLs synchronously
            let child_urls = self.collect_child_sitemaps(&body, &url)?;

            if !child_urls.is_empty() {
                // This is a sitemap index, add children to queue
                for child_url in child_urls {
                    queue.push_back(child_url.as_str().to_string());
                }
            } else {
                // Parse URL entries directly
                match self.parse_urlset(&body) {
                    Ok(entries) => all_entries.extend(entries),
                    Err(e) => tracing::warn!("Failed to parse URL set: {}", e),
                }
            }
        }

        Ok(all_entries)
    }

    /// Collect child sitemap URLs from a sitemap index XML
    fn collect_child_sitemaps(&self, xml: &str, base_url: &str) -> Result<Vec<url::Url>, anyhow::Error> {
        let mut urls = Vec::new();
        if !xml.contains("<sitemapindex") && !xml.contains("<sitemap>") {
            return Ok(urls);
        }

        let base = url::Url::parse(base_url)?;
        for cap in xml.split("<loc>").skip(1) {
            if let Some(loc) = cap.split("</loc>").next() {
                let loc = loc.trim();
                if let Ok(url) = base.join(loc) {
                    urls.push(url);
                }
            }
        }
        Ok(urls)
    }

    /// Parse URL entries from a sitemap URL set
    fn parse_urlset(&self, xml: &str) -> Result<Vec<SitemapEntry>, anyhow::Error> {
        let mut entries = Vec::new();

        if !xml.contains("<urlset") && !xml.contains("<url>") {
            return Ok(entries);
        }

        for cap in xml.split("<url>").skip(1) {
            if let Some(max) = self.max_entries {
                if entries.len() >= max {
                    break;
                }
            }

            let url = cap.split("<loc>").nth(1)
                .and_then(|s| s.split("</loc>").next())
                .map(|s| s.trim().to_string());

            let lastmod = cap.split("<lastmod>").nth(1)
                .and_then(|s| s.split("</lastmod>").next())
                .map(|s| s.trim().to_string());

            let changefreq = cap.split("<changefreq>").nth(1)
                .and_then(|s| s.split("</changefreq>").next())
                .map(|s| s.trim().to_string());

            let priority = cap.split("<priority>").nth(1)
                .and_then(|s| s.split("</priority>").next())
                .and_then(|s| s.trim().parse::<f32>().ok());

            if let Some(url_str) = url {
                if let Ok(url) = url::Url::parse(&url_str) {
                    entries.push(SitemapEntry {
                        url,
                        last_modified: lastmod,
                        change_frequency: changefreq,
                        priority,
                    });
                }
            }
        }

        Ok(entries)
    }

    /// Auto-discover sitemap URL from a website URL
    pub fn discover_sitemap_url(website_url: &str) -> String {
        let website_url = website_url.trim_end_matches('/');
        format!("{}/sitemap.xml", website_url)
    }

    /// Fetch and parse sitemap from a website's root
    pub async fn from_website(&self, website_url: &str) -> Result<Vec<SitemapEntry>, anyhow::Error> {
        let sitemap_url = Self::discover_sitemap_url(website_url);
        self.parse(&sitemap_url).await
    }
}

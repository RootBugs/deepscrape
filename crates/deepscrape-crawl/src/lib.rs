//! deepscrape-crawl: Deep web scraping and file extraction engine
//!
//! Extends deepscrape with:
//! - Recursive crawling with configurable depth
//! - URL frontier management and deduplication
//! - File download and extraction (PDFs, images, documents)
//! - Sitemap-based discovery
//! - Batch URL processing with concurrency control

pub mod crawler;
pub mod frontier;
pub mod extract;
pub mod download;
pub mod policy;
pub mod sitemap;

pub use crawler::{Crawler, CrawlConfig, CrawlResult, CrawledPage};
pub use frontier::{Frontier, FrontierEntry};
pub use extract::{FileExtractor, ExtractedFile, ExtractionFormat};
pub use download::{Downloader, DownloadConfig, DownloadedFile};
pub use policy::{CrawlPolicy, RateLimiter, RobotsCache};
pub use sitemap::{SitemapParser, SitemapEntry};

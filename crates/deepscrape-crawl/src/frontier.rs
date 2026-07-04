//! URL frontier for managing crawl queues with deduplication and prioritization.

use std::collections::{HashSet, VecDeque};
use url::Url;

/// A single entry in the crawl frontier
#[derive(Debug, Clone)]
pub struct FrontierEntry {
    pub url: Url,
    pub depth: u32,
    pub source_url: Option<Url>,
    pub priority: u8, // 0=highest, 255=lowest
}

/// Manages the queue of URLs to crawl with deduplication
#[derive(Debug)]
pub struct Frontier {
    queue: VecDeque<FrontierEntry>,
    visited: HashSet<String>,  // normalized URLs that have been visited
    enqueued: HashSet<String>, // normalized URLs in queue
    max_depth: u32,
    max_urls: Option<usize>,
    same_domain: bool,
    domain: Option<String>,
}

impl Frontier {
    pub fn new(max_depth: u32) -> Self {
        Self {
            queue: VecDeque::new(),
            visited: HashSet::new(),
            enqueued: HashSet::new(),
            max_depth,
            max_urls: None,
            same_domain: true,
            domain: None,
        }
    }

    pub fn with_max_urls(mut self, max: usize) -> Self {
        self.max_urls = Some(max);
        self
    }

    pub fn with_same_domain(mut self, same: bool) -> Self {
        self.same_domain = same;
        self
    }

    pub fn set_domain(&mut self, domain: &str) {
        self.domain = Some(domain.to_lowercase());
    }

    /// Add a URL to the frontier
    pub fn enqueue(&mut self, url: Url, depth: u32, source: Option<Url>) -> bool {
        // Check depth limit
        if depth > self.max_depth {
            return false;
        }

        let normalized = Self::normalize(&url);

        // Skip if already visited or enqueued
        if self.visited.contains(&normalized) || self.enqueued.contains(&normalized) {
            return false;
        }

        // Check domain restriction
        if self.same_domain {
            if let Some(ref domain) = self.domain {
                if let Some(host) = url.host_str() {
                    if !host.to_lowercase().contains(domain) {
                        return false;
                    }
                }
            }
        }

        // Check max URLs
        if let Some(max) = self.max_urls {
            if self.visited.len() + self.enqueued.len() >= max {
                return false;
            }
        }

        self.enqueued.insert(normalized);
        self.queue.push_back(FrontierEntry {
            url,
            depth,
            source_url: source,
            priority: depth as u8, // lower depth = higher priority
        });
        true
    }

    /// Get the next URL to crawl
    pub fn dequeue(&mut self) -> Option<FrontierEntry> {
        let entry = self.queue.pop_front()?;
        let normalized = Self::normalize(&entry.url);
        self.enqueued.remove(&normalized);
        self.visited.insert(normalized);
        Some(entry)
    }

    /// Check if frontier is empty
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Number of remaining URLs
    pub fn pending(&self) -> usize {
        self.queue.len()
    }

    /// Number of visited URLs
    pub fn visited_count(&self) -> usize {
        self.visited.len()
    }

    /// Normalize a URL for deduplication
    fn normalize(url: &Url) -> String {
        let mut normalized = url.clone();
        // Remove fragment
        normalized.set_fragment(None);
        // Remove trailing slash
        let mut s = normalized.as_str().to_string();
        if s.ends_with('/') {
            s.pop();
        }
        s.to_lowercase()
    }

    /// Reset the frontier
    pub fn reset(&mut self) {
        self.queue.clear();
        self.visited.clear();
        self.enqueued.clear();
    }
}

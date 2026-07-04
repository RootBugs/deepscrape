//! Crawling policies: rate limiting, robots.txt caching, politeness.

use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// Rate limiter for polite crawling with per-domain tracking
#[derive(Debug)]
pub struct RateLimiter {
    delays: HashMap<String, Duration>,
    last_access: HashMap<String, Instant>,
    default_delay: Duration,
}

impl RateLimiter {
    pub fn new(default_delay_ms: u64) -> Self {
        Self {
            delays: HashMap::new(),
            last_access: HashMap::new(),
            default_delay: Duration::from_millis(default_delay_ms),
        }
    }

    /// Set a custom delay for a specific domain
    pub fn set_domain_delay(&mut self, domain: &str, delay_ms: u64) {
        self.delays.insert(domain.to_lowercase(), Duration::from_millis(delay_ms));
    }

    /// Wait until it's polite to make the next request to a domain
    pub async fn wait_if_needed(&mut self, domain: &str) {
        let domain = domain.to_lowercase();
        let delay = self.delays.get(&domain).unwrap_or(&self.default_delay).clone();
        
        if let Some(last) = self.last_access.get(&domain) {
            let elapsed = last.elapsed();
            if elapsed < delay {
                let wait = delay - elapsed;
                tokio::time::sleep(wait).await;
            }
        }
        
        self.last_access.insert(domain, Instant::now());
    }
}

/// Cache for robots.txt rules
#[derive(Debug)]
pub struct RobotsCache {
    cache: Mutex<HashMap<String, RobotsRules>>,
}

#[derive(Debug, Clone)]
pub struct RobotsRules {
    pub disallowed: Vec<String>,
    pub allowed: Vec<String>,
    pub crawl_delay: Option<u64>,
    pub fetched_at: Instant,
}

impl RobotsCache {
    pub fn new() -> Self {
        Self {
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// Get cached rules for a domain
    pub async fn get(&self, domain: &str) -> Option<RobotsRules> {
        let cache = self.cache.lock().await;
        cache.get(&domain.to_lowercase()).cloned()
    }

    /// Set rules for a domain
    pub async fn set(&self, domain: &str, rules: RobotsRules) {
        let mut cache = self.cache.lock().await;
        cache.insert(domain.to_lowercase(), rules);
    }
}

/// Overall crawl policy combining rate limiting and robots.txt
#[derive(Debug)]
pub struct CrawlPolicy {
    pub rate_limiter: RateLimiter,
    pub robots_cache: RobotsCache,
    pub respect_robots_txt: bool,
    pub max_retries: u32,
    pub timeout_secs: u64,
    pub follow_redirects: bool,
}

impl CrawlPolicy {
    pub fn polite() -> Self {
        Self {
            rate_limiter: RateLimiter::new(1000), // 1 second default delay
            robots_cache: RobotsCache::new(),
            respect_robots_txt: true,
            max_retries: 3,
            timeout_secs: 30,
            follow_redirects: true,
        }
    }

    pub fn aggressive() -> Self {
        Self {
            rate_limiter: RateLimiter::new(100), // 100ms delay
            robots_cache: RobotsCache::new(),
            respect_robots_txt: false,
            max_retries: 2,
            timeout_secs: 15,
            follow_redirects: true,
        }
    }

    pub fn fast() -> Self {
        Self {
            rate_limiter: RateLimiter::new(10), // 10ms delay
            ..Self::polite()
        }
    }

    /// Fetch and cache robots.txt for a domain
    pub async fn fetch_robots(&mut self, domain: &str, client: &reqwest::Client) -> Result<(), anyhow::Error> {
        if !self.respect_robots_txt {
            return Ok(());
        }

        // Check cache first
        if self.robots_cache.get(domain).await.is_some() {
            return Ok(());
        }

        let url = format!("https://{}/robots.txt", domain);
        let response = client.get(&url).send().await?;
        
        if !response.status().is_success() {
            // No robots.txt, cache empty rules
            let rules = RobotsRules {
                disallowed: vec![],
                allowed: vec![],
                crawl_delay: None,
                fetched_at: Instant::now(),
            };
            self.robots_cache.set(domain, rules).await;
            return Ok(());
        }

        let body = response.text().await?;
        let mut disallowed = vec![];
        let mut allowed = vec![];
        let mut crawl_delay = None;
        let mut is_deepscrape = false;

        for line in body.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }

            // Check which user-agent section we're in
            if let Some(agent) = line.strip_prefix("User-agent:").map(|s| s.trim()) {
                is_deepscrape = agent == "*" || agent.eq_ignore_ascii_case("deepscrape");
                continue;
            }

            if is_deepscrape {
                if let Some(path) = line.strip_prefix("Disallow:").map(|s| s.trim()) {
                    disallowed.push(path.to_string());
                }
                if let Some(path) = line.strip_prefix("Allow:").map(|s| s.trim()) {
                    allowed.push(path.to_string());
                }
                if let Some(delay) = line.strip_prefix("Crawl-delay:").map(|s| s.trim()) {
                    crawl_delay = delay.parse::<u64>().ok();
                    if let Some(delay) = crawl_delay {
                        self.rate_limiter.set_domain_delay(domain, delay * 1000);
                    }
                }
            }
        }

        let rules = RobotsRules {
            disallowed,
            allowed,
            crawl_delay,
            fetched_at: Instant::now(),
        };
        self.robots_cache.set(domain, rules).await;
        Ok(())
    }

    /// Check if a path is allowed to be crawled
    pub async fn is_allowed(&self, url: &url::Url) -> bool {
        if !self.respect_robots_txt {
            return true;
        }

        let domain = url.host_str().unwrap_or("");
        let path = url.path();
        
        if let Some(rules) = self.robots_cache.get(domain).await {
            // Check disallow rules
            for disallowed in &rules.disallowed {
                if disallowed.is_empty() {
                    // Empty Disallow means all allowed
                    continue;
                }
                if path.starts_with(disallowed) {
                    // Check if there's an exception
                    let mut exception = false;
                    for allowed in &rules.allowed {
                        if path.starts_with(allowed) {
                            exception = true;
                            break;
                        }
                    }
                    if !exception {
                        return false;
                    }
                }
            }
        }
        true
    }
}

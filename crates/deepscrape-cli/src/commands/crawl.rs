//! Deep crawl command: recursively crawl websites with configurable depth.

use deepscrape_crawl::{Crawler, CrawlConfig, CrawlResult};

pub fn run(
    start_url: &str,
    depth: Option<u32>,
    max_pages: Option<usize>,
    concurrency: Option<usize>,
    download: bool,
    extract: bool,
    output: &str,
    sitemap: bool,
) -> Result<String, anyhow::Error> {
    let rt = tokio::runtime::Runtime::new()?;

    rt.block_on(async {
        let config = CrawlConfig {
            max_depth: depth.unwrap_or(2),
            max_pages,
            concurrency: concurrency.unwrap_or(5),
            same_domain: true,
            download_files: download,
            download_dir: "downloads".to_string(),
            file_extensions: vec![
                "pdf".into(), "jpg".into(), "png".into(), "gif".into(),
                "doc".into(), "docx".into(), "xls".into(), "xlsx".into(),
            ],
            extract_files: extract,
            output_format: output.to_string(),
            use_sitemap: sitemap,
            ..Default::default()
        };

        let crawler = Crawler::new(config);
        let result = crawler.crawl(start_url).await?;

        // Format output
        match output {
            "json" => Ok(serde_json::to_string_pretty(&result)?),
            "yaml" => Ok(serde_yaml::to_string(&result)?),
            _ => Ok(format_crawl_result_md(&result)),
        }
    })
}

fn format_crawl_result_md(result: &CrawlResult) -> String {
    let mut out = String::new();
    out.push_str(&format!("# Crawl Results: {}\n\n", result.start_url));
    out.push_str(&format!("- **Pages crawled**: {}\n", result.total_pages));
    out.push_str(&format!("- **Files downloaded**: {}\n", result.total_files));
    out.push_str(&format!("- **Links found**: {}\n", result.total_links));
    out.push_str(&format!("- **Duration**: {}ms\n\n", result.crawl_duration_ms));

    if !result.errors.is_empty() {
        out.push_str("## Errors\n\n");
        for err in &result.errors {
            out.push_str(&format!("- ⚠️ {}\n", err));
        }
        out.push_str("\n");
    }

    if !result.pages.is_empty() {
        out.push_str("## Pages\n\n");
        for (i, page) in result.pages.iter().enumerate() {
            out.push_str(&format!("### {}. {}\n", i + 1, page.url));
            if let Some(ref title) = page.title {
                out.push_str(&format!("**Title**: {}\n", title));
            }
            out.push_str(&format!("**Depth**: {} | **Time**: {}ms\n", page.depth, page.crawl_time_ms));
            out.push_str(&format!("**Links**: {} | **Files**: {}\n\n", page.links.len(), page.files.len()));

            // Show first 500 chars of content
            if !page.markdown.is_empty() {
                let preview: String = page.markdown.chars().take(500).collect();
                out.push_str(&preview);
                if page.markdown.len() > 500 {
                    out.push_str("...\n\n");
                } else {
                    out.push_str("\n\n");
                }
            }
        }
    }

    if !result.extracted_files.is_empty() {
        out.push_str("## Extracted Files\n\n");
        for file in &result.extracted_files {
            out.push_str(&format!("- **{}**: {} words\n", file.file_path, file.word_count));
            let preview: String = file.content.chars().take(300).collect();
            out.push_str(&format!("  ```\n{}\n  ```\n\n", preview));
        }
    }

    out
}

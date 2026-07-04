//! Extract command: extract all content from a URL (full page content + files).

use deepscrape_crawl::{Crawler, CrawlConfig};
use deepscrape_crawl::download::{Downloader, DownloadConfig};
use deepscrape_crawl::extract::{FileExtractor, ExtractionFormat};

pub fn run(
    url: &str,
    format: &str,
    output_dir: Option<&str>,
    download_files: bool,
    extract_files: bool,
) -> Result<String, anyhow::Error> {
    let rt = tokio::runtime::Runtime::new()?;

    rt.block_on(async {
        // First, scrape the page for content
        let config = CrawlConfig {
            max_depth: 0, // Only the page itself
            max_pages: Some(1),
            concurrency: 1,
            same_domain: true,
            download_files: false,
            file_extensions: vec!["pdf".into(), "jpg".into(), "png".into(), "gif".into()],
            extract_files: false,
            output_format: format.to_string(),
            ..Default::default()
        };

        let crawler = Crawler::new(config);
        let result = crawler.crawl(url).await?;

        let mut output = String::new();

        if let Some(page) = result.pages.first() {
            match format {
                "json" => {
                    output.push_str(&serde_json::to_string_pretty(&page)?);
                }
                "yaml" => {
                    output.push_str(&serde_yaml::to_string(&page)?);
                }
                "text" => {
                    output.push_str(&page.text);
                }
                _ => {
                    output.push_str(&page.markdown);
                }
            }

            // Download files if requested
            if download_files && !page.files.is_empty() {
                let dir = output_dir.unwrap_or("extracted_files");
                let dl_config = DownloadConfig {
                    output_dir: std::path::PathBuf::from(dir),
                    max_concurrent: 5,
                    ..Default::default()
                };
                let downloader = Downloader::new(dl_config);
                let results = downloader.download_many(&page.files).await;

                output.push_str("\n\n## Downloaded Files\n\n");
                for res in results {
                    match res {
                        Ok(file) => {
                            output.push_str(&format!("- ✅ {} -> {:?} ({} bytes)\n",
                                file.url, file.file_path, file.size_bytes));

                            // Extract text if requested
                            if extract_files {
                                let extractor = FileExtractor::new()
                                    .with_format(ExtractionFormat::Markdown);
                                if let Ok(extracted) = extractor.extract(&file.file_path.to_string_lossy()).await {
                                    output.push_str(&format!("  ```\n{}", &extracted.content[..extracted.content.len().min(200)]));
                                    if extracted.content.len() > 200 {
                                        output.push_str("...\n  ```\n");
                                    } else {
                                        output.push_str("\n  ```\n");
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            output.push_str(&format!("- ❌ {}: {}\n", page.url, e));
                        }
                    }
                }
            }
        }

        Ok(output)
    })
}

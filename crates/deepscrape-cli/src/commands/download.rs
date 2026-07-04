//! Download command: download files from a URL (PDFs, images, documents).

use deepscrape_crawl::Crawler;
use deepscrape_crawl::CrawlConfig;
use deepscrape_crawl::download::{Downloader, DownloadConfig, NamingStrategy};

pub fn run(
    url: &str,
    output_dir: &str,
    file_types: &[String],
    max_depth: u32,
    max_files: Option<usize>,
    naming: &str,
    extract: bool,
) -> Result<String, anyhow::Error> {
    let rt = tokio::runtime::Runtime::new()?;

    rt.block_on(async {
        // Crawl to find file links
        let extensions = if file_types.is_empty() {
            vec!["pdf".into(), "jpg".into(), "png".into(), "gif".into(),
                 "webp".into(), "doc".into(), "docx".into(), "xls".into(),
                 "xlsx".into(), "zip".into(), "tar".into(), "gz".into()]
        } else {
            file_types.to_vec()
        };

        let crawl_config = CrawlConfig {
            max_depth,
            max_pages: Some(50),
            concurrency: 5,
            same_domain: true,
            download_files: false, // We'll download separately
            file_extensions: extensions.clone(),
            extract_files: false,
            output_format: "json".to_string(),
            ..Default::default()
        };

        let crawler = Crawler::new(crawl_config);
        let result = crawler.crawl(url).await?;

        // Collect all unique file URLs
        let mut file_urls: Vec<String> = result.pages
            .iter()
            .flat_map(|p| p.files.clone())
            .collect();
        file_urls.sort();
        file_urls.dedup();

        if let Some(max) = max_files {
            file_urls.truncate(max);
        }

        let naming_strategy = match naming {
            "hash" => NamingStrategy::Hash,
            "timestamp" => NamingStrategy::Timestamp,
            _ => NamingStrategy::Original,
        };

        let dl_config = DownloadConfig {
            output_dir: std::path::PathBuf::from(output_dir),
            max_concurrent: 10,
            naming: naming_strategy,
            overwrite: false,
            ..Default::default()
        };

        let downloader = Downloader::new(dl_config);
        let results = downloader.download_many(&file_urls).await;

        let mut output = String::new();
        output.push_str(&format!("# File Download Results\n\n"));
        output.push_str(&format!("- **Source URL**: {}\n", url));
        output.push_str(&format!("- **Files found**: {}\n", file_urls.len()));
        output.push_str(&format!("- **Downloaded**: {}\n\n", results.iter().filter(|r| r.is_ok()).count()));

        for res in &results {
            match res {
                Ok(file) => {
                    output.push_str(&format!("- ✅ `{}` -> `{:?}` ({} bytes, {})\n",
                        file.url, file.file_path, file.size_bytes, file.mime_type));
                }
                Err(e) => {
                    output.push_str(&format!("- ❌ {}\n", e));
                }
            }
        }

        // Extract text from downloaded files
        if extract {
            output.push_str("\n## Extracted Text\n\n");
            let extractor = deepscrape_crawl::extract::FileExtractor::new()
                .with_format(deepscrape_crawl::extract::ExtractionFormat::Markdown);

            for res in results {
                if let Ok(file) = res {
                    if let Ok(extracted) = extractor.extract(&file.file_path.to_string_lossy()).await {
                        output.push_str(&format!("### {}\n\n", file.file_path.display()));
                        let preview: String = extracted.content.chars().take(500).collect();
                        output.push_str(&format!("{}\n\n", preview));
                    }
                }
            }
        }

        Ok(output)
    })
}

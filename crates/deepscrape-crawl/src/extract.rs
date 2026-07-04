//! File content extraction: PDF text, image OCR, document parsing.

use std::path::Path;
use serde::{Deserialize, Serialize};
use chrono::Utc;

/// Supported extraction output formats
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ExtractionFormat {
    Text,
    Markdown,
    Json,
    Csv,
}

impl Default for ExtractionFormat {
    fn default() -> Self {
        Self::Markdown
    }
}

/// Metadata for an extracted file
#[derive(Debug, Clone, Serialize)]
pub struct ExtractedFile {
    pub source_url: Option<String>,
    pub file_path: String,
    pub file_type: String,
    pub title: Option<String>,
    pub content: String,
    pub extraction_time: String,
    pub word_count: usize,
}

/// File extraction engine for various document types
pub struct FileExtractor {
    /// Maximum characters to extract per file
    pub max_length: usize,
    /// Whether to include file metadata in output
    pub include_metadata: bool,
    /// Extraction format
    pub format: ExtractionFormat,
}

impl Default for FileExtractor {
    fn default() -> Self {
        Self {
            max_length: 1_000_000, // 1MB max
            include_metadata: true,
            format: ExtractionFormat::Markdown,
        }
    }
}

impl FileExtractor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_format(mut self, format: ExtractionFormat) -> Self {
        self.format = format;
        self
    }

    pub fn with_max_length(mut self, max: usize) -> Self {
        self.max_length = max;
        self
    }

    /// Extract content from a file based on its extension
    pub async fn extract(&self, file_path: &str) -> Result<ExtractedFile, anyhow::Error> {
        let path = Path::new(file_path);
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();

        let file_type = match extension.as_str() {
            "pdf" => "application/pdf",
            "txt" | "md" => "text/plain",
            "csv" => "text/csv",
            "json" => "application/json",
            "html" | "htm" => "text/html",
            "xml" => "application/xml",
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => "image",
            "docx" | "doc" => "application/msword",
            "xlsx" | "xls" => "application/vnd.ms-excel",
            _ => "application/octet-stream",
        };

        let content = match extension.as_str() {
            "txt" | "md" => self.extract_text(file_path).await?,
            "html" | "htm" => self.extract_html(file_path).await?,
            "json" => self.format_json_file(file_path).await?,
            "csv" => self.format_csv_file(file_path).await?,
            "pdf" => self.extract_pdf(file_path).await?,
            "png" | "jpg" | "jpeg" | "gif" | "webp" => {
                self.extract_image_text(file_path).await?
            }
            _ => {
                // Try as plain text
                self.extract_text(file_path).await.unwrap_or_else(|_| {
                    format!("[Binary file: {} - {} bytes]", file_path, 
                        std::fs::metadata(file_path).map(|m| m.len()).unwrap_or(0))
                })
            }
        };

        let word_count = content.split_whitespace().count();
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string());

        Ok(ExtractedFile {
            source_url: None,
            file_path: file_path.to_string(),
            file_type: file_type.to_string(),
            title,
            content,
            extraction_time: Utc::now().to_rfc3339(),
            word_count,
        })
    }

    /// Extract text from a plain text file
    async fn extract_text(&self, file_path: &str) -> Result<String, anyhow::Error> {
        let content = tokio::fs::read_to_string(file_path).await?;
        let content = self.truncate(content);
        Ok(content)
    }

    /// Extract text from an HTML file
    async fn extract_html(&self, file_path: &str) -> Result<String, anyhow::Error> {
        let html = tokio::fs::read_to_string(file_path).await?;
        
        // Basic HTML to text conversion
        let text = html2text::from_read(html.as_bytes(), usize::MAX);
        
        Ok(self.truncate(text))
    }

    /// Extract text from a PDF file
    async fn extract_pdf(&self, file_path: &str) -> Result<String, anyhow::Error> {
        // Try pdf-extract if available, otherwise fallback to basic
        let content = tokio::fs::read(file_path).await?;
        
        // Use a simple approach: check if we can read it as text
        match std::str::from_utf8(&content) {
            Ok(text) => {
                // It's text-based (likely a text PDF or plain file)
                Ok(self.truncate(text.to_string()))
            }
            Err(_) => {
                // Binary PDF - try to extract text
                // For now, provide basic info since pdf-extract has complex deps
                let size = content.len();
                Ok(format!(
                    "[PDF file: {} - {} bytes - Use pdf-extract for text extraction]",
                    file_path, size
                ))
            }
        }
    }

    /// Extract text from images (placeholder for OCR)
    async fn extract_image_text(&self, file_path: &str) -> Result<String, anyhow::Error> {
        let metadata = std::fs::metadata(file_path)?;
        Ok(format!(
            "[Image file: {} - {} bytes - OCR not yet available]",
            file_path,
            metadata.len()
        ))
    }

    /// Format a JSON file with pretty printing
    async fn format_json_file(&self, file_path: &str) -> Result<String, anyhow::Error> {
        let content = tokio::fs::read_to_string(file_path).await?;
        let value: serde_json::Value = serde_json::from_str(&content)?;
        let formatted = serde_json::to_string_pretty(&value)?;
        Ok(self.truncate(formatted))
    }

    /// Format a CSV file as table
    async fn format_csv_file(&self, file_path: &str) -> Result<String, anyhow::Error> {
        let content = tokio::fs::read_to_string(file_path).await?;
        let mut reader = csv::Reader::from_reader(content.as_bytes());
        let mut output = String::new();
        
        // Headers
        if let Ok(headers) = reader.headers() {
            output.push_str(&headers.iter().collect::<Vec<_>>().join(" | "));
            output.push('\n');
            output.push_str(&"-".repeat(output.len().saturating_sub(1)));
            output.push('\n');
        }

        // Rows (limit to 1000 rows)
        for (i, result) in reader.records().enumerate() {
            if i >= 1000 {
                output.push_str(&format!("\n... {} more rows", reader.records().count()));
                break;
            }
            if let Ok(record) = result {
                output.push_str(&record.iter().collect::<Vec<_>>().join(" | "));
                output.push('\n');
            }
        }

        Ok(self.truncate(output))
    }

    fn truncate(&self, s: String) -> String {
        if s.len() > self.max_length {
            let mut truncated = s[..self.max_length].to_string();
            truncated.push_str("\n\n[... content truncated ...]");
            truncated
        } else {
            s
        }
    }
}

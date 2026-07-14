use deepscrape_core::CliError;
use serde_json::{json, Value};
use tracing::{debug, info, warn};

use crate::config::{load_config, LlmConfig};

pub struct LocalLlm {
    pub endpoint: String,
    pub model: String,
    client: reqwest::Client,
    format: LlmFormat,
}

#[derive(Debug, Clone, PartialEq)]
enum LlmFormat {
    Ollama,
    OpenAi,
}

impl LocalLlm {
    pub fn ollama(model: &str) -> Self {
        Self {
            endpoint: "http://localhost:11434".to_string(),
            model: model.to_string(),
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(120))
                .build()
                .expect("failed to build HTTP client"),
            format: LlmFormat::Ollama,
        }
    }

    pub fn openai_compatible(endpoint: &str, model: &str) -> Self {
        Self {
            endpoint: endpoint.trim_end_matches('/').to_string(),
            model: model.to_string(),
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(120))
                .build()
                .expect("failed to build HTTP client"),
            format: LlmFormat::OpenAi,
        }
    }

    pub fn from_config(config: &LlmConfig) -> Option<Self> {
        let endpoint = config.endpoint.as_deref()?;
        let model = config.modelname.as_deref().unwrap_or("llama3");

        if endpoint.contains("ollama") || endpoint.contains("11434") {
            Some(Self::ollama(model))
        } else {
            Some(Self::openai_compatible(endpoint, model))
        }
    }

    pub async fn is_available(&self) -> bool {
        let url = match self.format {
            LlmFormat::Ollama => format!("{}/api/tags", self.endpoint),
            LlmFormat::OpenAi => format!("{}/v1/models", self.endpoint),
        };

        match self.client.get(&url).send().await {
            Ok(resp) => resp.status().is_success(),
            Err(_) => false,
        }
    }

    pub async fn generate(&self, prompt: &str, system: &str) -> Result<String, CliError> {
        match self.format {
            LlmFormat::Ollama => self.generate_ollama(prompt, system).await,
            LlmFormat::OpenAi => self.generate_openai(prompt, system).await,
        }
    }

    async fn generate_ollama(&self, prompt: &str, system: &str) -> Result<String, CliError> {
        let url = format!("{}/api/generate", self.endpoint);
        let body = json!({
            "model": self.model,
            "prompt": prompt,
            "system": system,
            "stream": false,
            "options": {
                "temperature": 0.1,
                "num_predict": 4096
            }
        });

        let resp = self.client.post(&url).json(&body).send().await.map_err(|e| {
            CliError::http(format!("Ollama request failed: {e}"))
        })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(CliError::http(format!("Ollama error {status}: {body}")));
        }

        let val: Value = resp.json().await.map_err(|e| {
            CliError::http(format!("Failed to parse Ollama response: {e}"))
        })?;

        let content = val.get("response")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        if content.is_empty() {
            return Err(CliError::empty_result("Ollama returned empty response"));
        }

        Ok(content)
    }

    async fn generate_openai(&self, prompt: &str, system: &str) -> Result<String, CliError> {
        let url = format!("{}/v1/chat/completions", self.endpoint);

        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("Content-Type", "application/json".parse().unwrap());

        let body = json!({
            "model": self.model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": prompt}
            ],
            "temperature": 0.1,
            "max_tokens": 4096,
            "stream": false
        });

        let resp = self.client.post(&url)
            .headers(headers)
            .json(&body)
            .send()
            .await
            .map_err(|e| CliError::http(format!("LLM request failed: {e}")))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(CliError::http(format!("LLM error {status}: {body}")));
        }

        let val: Value = resp.json().await.map_err(|e| {
            CliError::http(format!("Failed to parse LLM response: {e}"))
        })?;

        let content = val.get("choices")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .to_string();

        if content.is_empty() {
            return Err(CliError::empty_result("LLM returned empty response"));
        }

        Ok(content)
    }
}

pub async fn detect_local_llm() -> Option<LocalLlm> {
    let config = load_config();

    if let Some(llm) = LocalLlm::from_config(&config.llm) {
        if llm.is_available().await {
            info!(endpoint = %llm.endpoint, model = %llm.model, "Found local LLM from config");
            return Some(llm);
        }
    }

    if let Ok(val) = std::env::var("DEEPSCRAPE_LOCAL_LLM") {
        let parts: Vec<&str> = val.splitn(2, '/').collect();
        let endpoint = parts[0];
        let model = parts.get(1).unwrap_or(&"llama3");

        let llm = if endpoint.contains("11434") || endpoint.contains("ollama") {
            LocalLlm::ollama(model)
        } else {
            LocalLlm::openai_compatible(endpoint, model)
        };

        if llm.is_available().await {
            info!(endpoint = %llm.endpoint, model = %llm.model, "Found local LLM from env");
            return Some(llm);
        }
    }

    let ollama = LocalLlm::ollama("llama3");
    if ollama.is_available().await {
        info!("Found Ollama on localhost:11434");
        return Some(ollama);
    }

    warn!("No local LLM detected");
    None
}

pub fn clean_llm_output(content: &str) -> String {
    let mut cleaned = content.to_string();

    while let Some(start) = cleaned.find("<think>") {
        if let Some(end) = cleaned.find("</think>") {
            cleaned = format!("{}{}", &cleaned[..start], &cleaned[end + 8..]);
        } else {
            cleaned = cleaned[..start].to_string();
            break;
        }
    }

    while let Some(start) = cleaned.find("<thinking>") {
        if let Some(end) = cleaned.find("</thinking>") {
            cleaned = format!("{}{}", &cleaned[..start], &cleaned[end + 11..]);
        } else {
            cleaned = cleaned[..start].to_string();
            break;
        }
    }

    let trimmed = cleaned.trim();
    let trimmed = trimmed.strip_prefix("```yaml").or_else(|| trimmed.strip_prefix("```")).unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix("```").unwrap_or(trimmed);

    trimmed.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clean_llm_output_think_tags() {
        let input = "<think>reasoning here</think>actual content";
        assert_eq!(clean_llm_output(input), "actual content");
    }

    #[test]
    fn test_clean_llm_output_yaml_fencing() {
        let input = "```yaml\nsite: test\nname: top\n```";
        assert_eq!(clean_llm_output(input), "site: test\nname: top");
    }

    #[test]
    fn test_clean_llm_output_plain() {
        let input = "site: test\nname: top";
        assert_eq!(clean_llm_output(input), "site: test\nname: top");
    }

    #[test]
    fn test_ollama_constructor() {
        let llm = LocalLlm::ollama("llama3");
        assert_eq!(llm.endpoint, "http://localhost:11434");
        assert_eq!(llm.model, "llama3");
        assert_eq!(llm.format, LlmFormat::Ollama);
    }

    #[test]
    fn test_openai_constructor() {
        let llm = LocalLlm::openai_compatible("http://localhost:8080", "codellama");
        assert_eq!(llm.endpoint, "http://localhost:8080");
        assert_eq!(llm.model, "codellama");
        assert_eq!(llm.format, LlmFormat::OpenAi);
    }
}

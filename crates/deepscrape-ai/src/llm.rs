//! LLM client for AI-powered adapter generation.
//! Supports both cloud API (deepscrape.ai) and local LLMs (Ollama, OpenAI-compatible).
//! Automatically falls back to local LLM when cloud is unavailable.

use deepscrape_core::CliError;
use serde_json::{json, Value};
use tracing::{debug, info, warn};

use crate::config::api_base;
use crate::local_llm::{detect_local_llm, clean_llm_output, LocalLlm};

/// Send captured page data to server API and get back a YAML adapter.
/// Falls back to local LLM if server is unavailable or token is missing.
pub async fn generate_with_llm(
    token: &str,
    captured_data: &Value,
    goal: &str,
    site: &str,
) -> Result<String, CliError> {
    // Try cloud API first
    if !token.is_empty() {
        match generate_with_cloud(token, captured_data, goal, site).await {
            Ok(yaml) => return Ok(yaml),
            Err(e) => {
                warn!(error = %e, "Cloud AI failed, trying local LLM");
            }
        }
    }

    // Fallback to local LLM
    generate_with_local(captured_data, goal, site).await
}

/// Generate adapter using cloud API (deepscrape.ai).
async fn generate_with_cloud(
    token: &str,
    captured_data: &Value,
    goal: &str,
    _site: &str,
) -> Result<String, CliError> {
    let endpoint = format!("{}/api/ai/generate-adapter", api_base());

    info!(endpoint = %endpoint, "Calling cloud AI for adapter generation");

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| CliError::http(format!("Failed to create HTTP client: {e}")))?;

    let captured_str = serde_json::to_string(captured_data)
        .unwrap_or_else(|_| captured_data.to_string());

    let request_body = json!({
        "captured_data": captured_str,
        "goal": goal,
        "stream": false
    });

    debug!(body_size = request_body.to_string().len(), "Sending AI request");

    let resp = client
        .post(&endpoint)
        .header("Authorization", format!("Bearer {}", token))
        .header("Content-Type", "application/json")
        .header("User-Agent", crate::config::user_agent())
        .json(&request_body)
        .send()
        .await
        .map_err(|e| CliError::http(format!("AI request failed: {e}")))?;

    if resp.status().as_u16() == 403 {
        return Err(CliError::http("Token invalid or expired"));
    }
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(CliError::http(format!("AI API error {status}: {}", body.chars().take(500).collect::<String>())));
    }

    let resp_json: Value = resp.json().await
        .map_err(|e| CliError::http(format!("Failed to parse AI response: {e}")))?;

    let content = if let Some(choices) = resp_json.get("choices") {
        choices.get(0)
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .to_string()
    } else {
        return Err(CliError::http("Unexpected AI response format"));
    };

    let yaml = clean_llm_output(&content);

    if yaml.is_empty() {
        return Err(CliError::empty_result("AI returned empty content"));
    }

    info!(yaml_len = yaml.len(), "AI generated adapter YAML (cloud)");
    Ok(yaml)
}

/// Generate adapter using local LLM (Ollama or OpenAI-compatible).
async fn generate_with_local(
    captured_data: &Value,
    goal: &str,
    site: &str,
) -> Result<String, CliError> {
    let llm = detect_local_llm().await.ok_or_else(|| {
        CliError::config("No local LLM found. Install Ollama (https://ollama.com) or configure DEEPSCRAPE_LOCAL_LLM env var.")
    })?;

    info!(endpoint = %llm.endpoint, model = %llm.model, "Using local LLM for adapter generation");

    let system_prompt = "You are an expert at creating YAML adapter configurations for web scraping. Given captured page data, generate a valid YAML adapter that follows this format:

site: <site_name>
name: <command_name>
description: <description>
domain: <domain>
strategy: public|cookie|header|intercept
browser: false

args:
  limit:
    type: int
    default: 20
    description: Number of items

pipeline:
  - fetch:
      url: <api_url>
  - map:
      field: value

columns: [field1, field2, field3]

Rules:
- Use fetch for public APIs, evaluate for browser-only APIs
- Include template variables like ${{ args.limit }}
- Keep pipeline steps minimal and clean
- Always include columns at the end
- Return ONLY the YAML, no explanation";

    let prompt = format!(
        "Generate a YAML adapter for {} (site: {})\n\nCaptured data:\n{}",
        goal,
        site,
        serde_json::to_string_pretty(captured_data).unwrap_or_default()
    );

    let content = llm.generate(&prompt, system_prompt).await?;
    let yaml = clean_llm_output(&content);

    if yaml.is_empty() {
        return Err(CliError::empty_result("Local LLM returned empty content"));
    }

    info!(yaml_len = yaml.len(), "AI generated adapter YAML (local)");
    Ok(yaml)
}

/// Try cloud first, fallback to local - with explicit error if both fail.
pub async fn generate_with_best_available(
    token: Option<&str>,
    captured_data: &Value,
    goal: &str,
    site: &str,
) -> Result<String, CliError> {
    if let Some(t) = token {
        if !t.is_empty() {
            match generate_with_cloud(t, captured_data, goal, site).await {
                Ok(yaml) => return Ok(yaml),
                Err(e) => warn!(error = %e, "Cloud AI failed"),
            }
        }
    }

    generate_with_local(captured_data, goal, site).await
}

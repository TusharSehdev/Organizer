use crate::config::validate_local_ollama_url;
use crate::sanitizer::{sanitize_filename, sanitize_relative_dir};
use crate::watcher::FileMetadata;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;

const LLM_TIMEOUT: Duration = Duration::from_millis(3500);
const HEALTH_TIMEOUT: Duration = Duration::from_millis(1500);
pub const MAX_LLM_QUESTIONS: u8 = 2;

#[derive(Debug, Error)]
pub enum LlmTransportError {
    #[error("Local endpoint validation error: {0}")]
    NonLoopback(String),
    #[error("HTTP request failed or timed out: {0}")]
    Http(String),
    #[error("Invalid response payload: {0}")]
    InvalidPayload(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OllamaMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct OllamaChatRequest {
    pub model: String,
    pub messages: Vec<OllamaMessage>,
    pub stream: bool,
    pub think: bool,
    pub keep_alive: String,
    pub format: serde_json::Value,
    pub options: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize)]
struct OllamaChatResponse {
    message: OllamaMessage,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct LlmRawSchemaOutput {
    pub status: String,
    #[serde(default)]
    pub question: Option<String>,
    #[serde(default)]
    pub options: Option<Vec<String>>,
    #[serde(default)]
    pub destination_dir: Option<String>,
    #[serde(default)]
    pub suggestions: Option<Vec<String>>,
    #[serde(default)]
    pub new_filename: Option<String>,
    #[serde(default)]
    pub create_new_folder: Option<bool>,
}

/// Suggested folder destination annotated with whether it already exists or would be created.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FolderSuggestion {
    pub path: String,
    pub is_new: bool,
}

/// Validated, sanitized routing decision returned to Fold's session state machine.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum LlmDecision {
    Thinking,
    Ask {
        question: String,
        options: Vec<String>,
        turn: u8,
    },
    Route {
        destination_dir: String,
        new_filename: String,
        create_new_folder: bool,
        suggestions: Vec<FolderSuggestion>,
    },
    OfflineFallback {
        reason: String,
        suggestions: Vec<FolderSuggestion>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OllamaHealth {
    pub connected: bool,
    pub model_available: bool,
    pub available_models: Vec<String>,
    pub error: Option<String>,
}

/// Abstraction over local LLM transport so tests can verify multi-turn flows without Ollama running.
pub trait LlmProvider: Send + Sync {
    fn chat<'a>(
        &'a self,
        base_url: &'a str,
        req: &'a OllamaChatRequest,
    ) -> Pin<Box<dyn Future<Output = Result<String, LlmTransportError>> + Send + 'a>>;
}

/// Production Ollama HTTP client locked strictly to loopback hosts and a 3500ms timeout.
pub struct OllamaProvider {
    client: reqwest::Client,
}

impl OllamaProvider {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(LLM_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { client }
    }
}

impl Default for OllamaProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl LlmProvider for OllamaProvider {
    fn chat<'a>(
        &'a self,
        base_url: &'a str,
        req: &'a OllamaChatRequest,
    ) -> Pin<Box<dyn Future<Output = Result<String, LlmTransportError>> + Send + 'a>> {
        Box::pin(async move {
            let parsed = validate_local_ollama_url(base_url)
                .map_err(|e| LlmTransportError::NonLoopback(e.to_string()))?;
            let endpoint = format!("{}/api/chat", parsed.as_str().trim_end_matches('/'));

            let resp = self
                .client
                .post(&endpoint)
                .json(req)
                .send()
                .await
                .map_err(|e| LlmTransportError::Http(e.to_string()))?;

            if !resp.status().is_success() {
                return Err(LlmTransportError::Http(format!(
                    "Ollama returned status {}",
                    resp.status()
                )));
            }

            let parsed_body: OllamaChatResponse = resp
                .json()
                .await
                .map_err(|e| LlmTransportError::InvalidPayload(e.to_string()))?;

            Ok(parsed_body.message.content)
        })
    }
}

/// Strict JSON Schema passed to Ollama's native `format` parameter.
pub fn ollama_response_schema() -> serde_json::Value {
    json!({
        "type": "object",
        "properties": {
            "status": { "type": "string", "enum": ["ask", "route"] },
            "question": { "type": "string" },
            "options": {
                "type": "array",
                "items": { "type": "string" },
                "maxItems": 4
            },
            "destination_dir": { "type": "string" },
            "suggestions": {
                "type": "array",
                "items": { "type": "string" },
                "maxItems": 4
            },
            "new_filename": { "type": "string" },
            "create_new_folder": { "type": "boolean" }
        },
        "required": ["status"]
    })
}

pub fn build_system_prompt(max_questions_left: u8) -> String {
    let turn_instruction = if max_questions_left == 0 {
        "FINAL TURN: You have already asked 2 questions. You MUST return status=\"route\" now with destination_dir, suggestions, and new_filename."
    } else {
        "You may ask at most 2 short questions total. If the filename is generic/ambiguous (e.g. scan_01.pdf, image.png, document.pdf, setup.exe) or you want to confirm context/project, return status=\"ask\" with 1 short question (< 8 words) and 3-4 concise options. If the intent is clear, return status=\"route\"."
    };

    format!(
        "You are Fold, a strict zero-read file organization router.
You ONLY ever see OS file metadata (name, extension, byte size, timestamp, source folder) and the user's existing folder tree. You never read file contents.

Rules:
1. Prefer existing folders from the tree, and also suggest clean new subfolder paths when helpful.
2. {turn_instruction}
3. When returning status=\"route\", ALWAYS include 2 to 4 relative folder paths in `suggestions` (mixing best existing folders and useful new folders), with `destination_dir` as the top choice.
4. Always preserve the original file extension in new_filename.
5. destination_dir and suggestions must be relative paths (no leading slash, no '..').
6. Output valid JSON strictly adhering to the provided schema."
    )
}

/// Generates fast zero-read local folder suggestions from filename/extension metadata and existing tree.
pub fn suggest_local_folders(
    file: &FileMetadata,
    existing_folders: &[String],
) -> Vec<FolderSuggestion> {
    let mut raw_candidates: Vec<String> = Vec::new();
    let lower_name = file.file_name.to_ascii_lowercase();
    let ext = file
        .extension
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();

    // 1. Existing folders whose name tokens match words in the filename.
    for folder in existing_folders {
        let leaf = folder.rsplit('/').next().unwrap_or(folder).to_ascii_lowercase();
        if leaf.len() >= 3 && lower_name.contains(&leaf) {
            raw_candidates.push(folder.clone());
        }
    }

    // 2. Semantic metadata hints from filename keywords and extension.
    if ["invoice", "receipt", "bill", "tax", "statement", "gst"]
        .iter()
        .any(|kw| lower_name.contains(kw))
    {
        raw_candidates.push("Finance/Invoices".to_string());
        raw_candidates.push("Finance/Receipts".to_string());
    }
    if ["resume", "cv", "offer", "contract", "nda", "agreement"]
        .iter()
        .any(|kw| lower_name.contains(kw))
    {
        raw_candidates.push("Work/Documents".to_string());
    }
    if ["screenshot", "screen shot", "img_"]
        .iter()
        .any(|kw| lower_name.contains(kw))
    {
        raw_candidates.push("Media/Screenshots".to_string());
    }

    match ext.as_str() {
        "pdf" | "doc" | "docx" | "txt" | "md" | "rtf" => {
            raw_candidates.push("Documents".to_string());
            raw_candidates.push("Work/Docs".to_string());
        }
        "png" | "jpg" | "jpeg" | "webp" | "svg" | "gif" | "heic" => {
            raw_candidates.push("Media/Images".to_string());
            raw_candidates.push("Design/Assets".to_string());
        }
        "mp4" | "mov" | "mkv" | "avi" | "webm" => {
            raw_candidates.push("Media/Videos".to_string());
        }
        "mp3" | "wav" | "flac" | "m4a" => {
            raw_candidates.push("Media/Audio".to_string());
        }
        "zip" | "tar" | "gz" | "7z" | "rar" => {
            raw_candidates.push("Archives".to_string());
        }
        "exe" | "msi" | "dmg" | "pkg" | "appimage" => {
            raw_candidates.push("Installers".to_string());
        }
        "csv" | "xlsx" | "xls" | "json" | "sql" => {
            raw_candidates.push("Data".to_string());
        }
        "py" | "rs" | "ts" | "tsx" | "js" | "html" | "css" => {
            raw_candidates.push("Projects/Code".to_string());
        }
        _ => {}
    }

    // 3. Top-level existing folders as fast fallbacks.
    for folder in existing_folders.iter().take(4) {
        raw_candidates.push(folder.clone());
    }

    dedup_suggestions(raw_candidates, existing_folders, 4)
}

fn dedup_suggestions(
    candidates: Vec<String>,
    existing_folders: &[String],
    limit: usize,
) -> Vec<FolderSuggestion> {
    let mut out: Vec<FolderSuggestion> = Vec::new();
    for raw in candidates {
        let Ok(rel) = sanitize_relative_dir(&raw) else {
            continue;
        };
        let posix = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        if posix.is_empty() {
            continue;
        }
        if out.iter().any(|s| s.path.eq_ignore_ascii_case(&posix)) {
            continue;
        }
        let exists = existing_folders
            .iter()
            .any(|f| f.eq_ignore_ascii_case(&posix));
        out.push(FolderSuggestion {
            path: posix,
            is_new: !exists,
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// Orchestrates multi-turn metadata-only routing with a local LLM provider.
pub struct LlmRouter {
    provider: Arc<dyn LlmProvider>,
}

impl LlmRouter {
    pub fn new(provider: Arc<dyn LlmProvider>) -> Self {
        Self { provider }
    }

    pub async fn evaluate(
        &self,
        base_url: &str,
        model: &str,
        file: &FileMetadata,
        folder_tree: &str,
        existing_folders: &[String],
        qa_history: &[(String, String)],
        batch_count: usize,
    ) -> LlmDecision {
        let turn = qa_history.len() as u8;
        let questions_left = MAX_LLM_QUESTIONS.saturating_sub(turn);

        let mut messages = vec![OllamaMessage {
            role: "system".to_string(),
            content: build_system_prompt(questions_left),
        }];

        let tree_block = if folder_tree.trim().is_empty() {
            "(Archive root is currently empty — suggest a clean top-level folder like Finance/ or Work/)"
        } else {
            folder_tree
        };

        let batch_note = if batch_count > 1 {
            format!("\nBatch context: {} files arrived together; lead file shown below.", batch_count)
        } else {
            String::new()
        };

        let user_context = format!(
            "File metadata:\n- file_name: {}\n- extension: {}\n- size_bytes: {}\n- created_at: {}\n- source_folder: {}{}\n\nExisting Archive Folders:\n{}",
            file.file_name,
            file.extension.as_deref().unwrap_or("none"),
            file.size_bytes,
            file.created_at,
            file.source_folder,
            batch_note,
            tree_block
        );

        messages.push(OllamaMessage {
            role: "user".to_string(),
            content: user_context,
        });

        for (q, a) in qa_history {
            messages.push(OllamaMessage {
                role: "assistant".to_string(),
                content: json!({ "status": "ask", "question": q }).to_string(),
            });
            messages.push(OllamaMessage {
                role: "user".to_string(),
                content: format!("Answer: {}", a),
            });
        }

        if questions_left == 0 {
            messages.push(OllamaMessage {
                role: "user".to_string(),
                content: "Provide the final destination_dir and new_filename with status=\"route\" now.".to_string(),
            });
        }

        let req = OllamaChatRequest {
            model: model.to_string(),
            messages,
            stream: false,
            think: false,
            keep_alive: "30m".to_string(),
            format: ollama_response_schema(),
            options: json!({ "temperature": 0.1 }),
        };

        let raw_content = match self.provider.chat(base_url, &req).await {
            Ok(c) => c,
            Err(err) => {
                return LlmDecision::OfflineFallback {
                    reason: err.to_string(),
                    suggestions: suggest_local_folders(file, existing_folders),
                };
            }
        };

        parse_and_validate_llm_output(&raw_content, file, existing_folders, turn)
    }
}

fn parse_and_validate_llm_output(
    raw_content: &str,
    file: &FileMetadata,
    existing_folders: &[String],
    turn: u8,
) -> LlmDecision {
    let parsed: LlmRawSchemaOutput = match serde_json::from_str(raw_content.trim()) {
        Ok(v) => v,
        Err(err) => {
            return LlmDecision::OfflineFallback {
                reason: format!("Invalid JSON from Ollama: {}", err),
                suggestions: suggest_local_folders(file, existing_folders),
            };
        }
    };

    // Enforce the strict max 2 questions limit regardless of model output.
    if parsed.status == "ask" && turn < MAX_LLM_QUESTIONS {
        let question = parsed
            .question
            .unwrap_or_default()
            .trim()
            .to_string();
        if question.is_empty() {
            return LlmDecision::OfflineFallback {
                reason: "LLM returned empty question".to_string(),
                suggestions: suggest_local_folders(file, existing_folders),
            };
        }
        let options: Vec<String> = parsed
            .options
            .unwrap_or_default()
            .into_iter()
            .map(|o| o.trim().to_string())
            .filter(|o| !o.is_empty())
            .take(4)
            .collect();

        return LlmDecision::Ask {
            question,
            options,
            turn: turn + 1,
        };
    }

    // Route state (or forced route on turn >= 2 if destination_dir was provided).
    let raw_dir = parsed.destination_dir.unwrap_or_default();
    let sanitized_rel = match sanitize_relative_dir(&raw_dir) {
        Ok(p) => p,
        Err(_) => {
            return LlmDecision::OfflineFallback {
                reason: "Rejected unsafe destination path from LLM".to_string(),
                suggestions: suggest_local_folders(file, existing_folders),
            };
        }
    };

    let rel_posix = sanitized_rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");

    let raw_name = parsed
        .new_filename
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&file.file_name);

    let clean_name = match sanitize_filename(raw_name, file.extension.as_deref(), false) {
        Ok(name) => name,
        Err(_) => file.file_name.clone(),
    };

    let folder_exists = existing_folders
        .iter()
        .any(|f| f.eq_ignore_ascii_case(&rel_posix));
    let create_new = if rel_posix.is_empty() {
        false
    } else {
        parsed.create_new_folder.unwrap_or(!folder_exists) && !folder_exists
    };

    let mut suggestion_inputs: Vec<String> = Vec::new();
    if !rel_posix.is_empty() {
        suggestion_inputs.push(rel_posix.clone());
    }
    if let Some(model_suggestions) = parsed.suggestions {
        suggestion_inputs.extend(model_suggestions);
    }
    for local in suggest_local_folders(file, existing_folders) {
        suggestion_inputs.push(local.path);
    }
    let suggestions = dedup_suggestions(suggestion_inputs, existing_folders, 3);

    let final_dir = if rel_posix.is_empty() {
        suggestions
            .first()
            .map(|s| s.path.clone())
            .unwrap_or_default()
    } else {
        rel_posix
    };

    LlmDecision::Route {
        destination_dir: final_dir,
        new_filename: clean_name,
        create_new_folder: create_new,
        suggestions,
    }
}

/// Checks local/private Ollama availability and whether the configured model is installed.
pub async fn check_ollama_health(base_url: &str, configured_model: &str) -> OllamaHealth {
    let parsed = match validate_local_ollama_url(base_url) {
        Ok(u) => u,
        Err(e) => {
            return OllamaHealth {
                connected: false,
                model_available: false,
                available_models: Vec::new(),
                error: Some(e.to_string()),
            };
        }
    };

    let client = match reqwest::Client::builder()
        .no_proxy()
        .timeout(HEALTH_TIMEOUT)
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return OllamaHealth {
                connected: false,
                model_available: false,
                available_models: Vec::new(),
                error: Some(e.to_string()),
            };
        }
    };

    let tags_url = format!("{}/api/tags", parsed.as_str().trim_end_matches('/'));
    let Ok(resp) = client.get(&tags_url).send().await else {
        return OllamaHealth {
            connected: false,
            model_available: false,
            available_models: Vec::new(),
            error: Some("Ollama is not reachable at configured endpoint".to_string()),
        };
    };

    if !resp.status().is_success() {
        return OllamaHealth {
            connected: false,
            model_available: false,
            available_models: Vec::new(),
            error: Some(format!("HTTP {}", resp.status())),
        };
    }

    #[derive(Deserialize)]
    struct TagsResp {
        #[serde(default)]
        models: Vec<TagModel>,
    }
    #[derive(Deserialize)]
    struct TagModel {
        name: String,
    }

    let Ok(body) = resp.json::<TagsResp>().await else {
        return OllamaHealth {
            connected: true,
            model_available: false,
            available_models: Vec::new(),
            error: Some("Unexpected /api/tags response".to_string()),
        };
    };

    let models: Vec<String> = body.models.into_iter().map(|m| m.name).collect();
    let target = configured_model.trim();
    let model_available = models.iter().any(|m| {
        m == target || m.strip_suffix(":latest") == Some(target) || target.strip_suffix(":latest") == Some(m.as_str())
    });

    OllamaHealth {
        connected: true,
        model_available,
        available_models: models,
        error: None,
    }
}

/// Pre-loads the configured Ollama model in the background (`keep_alive: 30m`) so cold VRAM loads
/// do not trigger the 3500ms interactive timeout when the first file arrives.
pub async fn warm_up_ollama(base_url: &str, model: &str) {
    let Ok(parsed) = validate_local_ollama_url(base_url) else {
        return;
    };
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
    else {
        return;
    };
    let endpoint = format!("{}/api/generate", parsed.as_str().trim_end_matches('/'));
    let _ = client
        .post(&endpoint)
        .json(&json!({
            "model": model,
            "keep_alive": "30m"
        }))
        .send()
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct MockProvider {
        responses: Mutex<VecDeque<Result<String, LlmTransportError>>>,
    }

    impl MockProvider {
        fn with_responses(items: Vec<Result<String, LlmTransportError>>) -> Self {
            Self {
                responses: Mutex::new(VecDeque::from(items)),
            }
        }
    }

    impl LlmProvider for MockProvider {
        fn chat<'a>(
            &'a self,
            _base_url: &'a str,
            _req: &'a OllamaChatRequest,
        ) -> Pin<Box<dyn Future<Output = Result<String, LlmTransportError>> + Send + 'a>> {
            Box::pin(async move {
                self.responses
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| Err(LlmTransportError::Http("No more mock items".into())))
            })
        }
    }

    fn sample_file() -> FileMetadata {
        FileMetadata {
            file_path: "C:/Users/demo/Downloads/scan_004.pdf".to_string(),
            file_name: "scan_004.pdf".to_string(),
            extension: Some("pdf".to_string()),
            size_bytes: 245_760,
            created_at: "2026-12-04T12:00:00Z".to_string(),
            source_folder: "Downloads".to_string(),
        }
    }

    #[tokio::test]
    async fn test_multi_turn_ask_to_route_flow() {
        let provider = Arc::new(MockProvider::with_responses(vec![
            Ok(json!({
                "status": "ask",
                "question": "Which category does this scan belong to?",
                "options": ["Finance", "Work", "Personal"]
            })
            .to_string()),
            Ok(json!({
                "status": "ask",
                "question": "Which year or subfolder?",
                "options": ["Invoices/2026", "Taxes"]
            })
            .to_string()),
            Ok(json!({
                "status": "route",
                "destination_dir": "Finance/Invoices/2026",
                "new_filename": "2026-12_Receipt.pdf",
                "create_new_folder": false
            })
            .to_string()),
        ]));

        let router = LlmRouter::new(provider);
        let file = sample_file();
        let existing = vec!["Finance".to_string(), "Finance/Invoices/2026".to_string()];

        let d1 = router
            .evaluate("http://127.0.0.1:11434", "qwen2.5:3b", &file, "Finance/", &existing, &[], 1)
            .await;
        assert!(matches!(d1, LlmDecision::Ask { turn: 1, .. }));

        let qa1 = vec![("Which category?".to_string(), "Finance".to_string())];
        let d2 = router
            .evaluate("http://127.0.0.1:11434", "qwen2.5:3b", &file, "Finance/", &existing, &qa1, 1)
            .await;
        assert!(matches!(d2, LlmDecision::Ask { turn: 2, .. }));

        let qa2 = vec![
            ("Which category?".to_string(), "Finance".to_string()),
            ("Which year?".to_string(), "Invoices/2026".to_string()),
        ];
        let d3 = router
            .evaluate("http://127.0.0.1:11434", "qwen2.5:3b", &file, "Finance/", &existing, &qa2, 1)
            .await;
        match d3 {
            LlmDecision::Route {
                destination_dir,
                new_filename,
                create_new_folder,
                suggestions,
            } => {
                assert_eq!(destination_dir, "Finance/Invoices/2026");
                assert_eq!(new_filename, "2026-12_Receipt.pdf");
                assert!(!create_new_folder);
                assert!(!suggestions.is_empty());
                assert_eq!(suggestions[0].path, "Finance/Invoices/2026");
                assert!(!suggestions[0].is_new);
            }
            other => panic!("Expected Route, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn test_malformed_json_and_traversal_fallback() {
        let provider = Arc::new(MockProvider::with_responses(vec![
            Ok("not valid json {{{".to_string()),
            Ok(json!({
                "status": "route",
                "destination_dir": "../../etc",
                "new_filename": "passwd.pdf"
            })
            .to_string()),
            Err(LlmTransportError::Http("connection refused".into())),
        ]));

        let router = LlmRouter::new(provider);
        let file = sample_file();

        let d1 = router
            .evaluate("http://127.0.0.1:11434", "qwen2.5:3b", &file, "", &[], &[], 1)
            .await;
        assert!(matches!(d1, LlmDecision::OfflineFallback { .. }));

        let d2 = router
            .evaluate("http://127.0.0.1:11434", "qwen2.5:3b", &file, "", &[], &[], 1)
            .await;
        assert!(matches!(d2, LlmDecision::OfflineFallback { .. }));

        let d3 = router
            .evaluate("http://127.0.0.1:11434", "qwen2.5:3b", &file, "", &[], &[], 1)
            .await;
        assert!(matches!(d3, LlmDecision::OfflineFallback { .. }));
    }

    #[tokio::test]
    async fn test_turn_limit_prevents_third_question() {
        let provider = Arc::new(MockProvider::with_responses(vec![Ok(json!({
            "status": "ask",
            "question": "Third question should be blocked",
            "options": ["A", "B"]
        })
        .to_string())]));

        let router = LlmRouter::new(provider);
        let file = sample_file();
        let qa2 = vec![
            ("Q1".to_string(), "Finance".to_string()),
            ("Q2".to_string(), "2026".to_string()),
        ];

        let decision = router
            .evaluate("http://127.0.0.1:11434", "qwen2.5:3b", &file, "", &[], &qa2, 1)
            .await;
        // Turn >= 2 never yields Ask.
        assert!(!matches!(decision, LlmDecision::Ask { .. }));
    }
}

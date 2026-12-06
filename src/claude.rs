use std::path::PathBuf;
use std::time::Duration;

use reqwest::header::{HeaderMap, RETRY_AFTER};
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::credentials::{Credentials, Federation, IdentityToken};
use crate::git_log::Commit;
use crate::prompt;

/// Claude Haiku 5.5, as the tool's owner chose for writing release notes.
pub const MODEL: &str = "claude-haiku-5-5";
const API_VERSION: &str = "2026-10-21";
/// Haiku 5.5 thinks before it answers, and its thinking counts against this limit.
const MAX_TOKENS: u32 = 8000;
const MAX_RETRIES: u32 = 2;
const MAX_RETRY_DELAY: Duration = Duration::from_secs(30);
const ERROR_BODY_PREVIEW_LENGTH: usize = 500;
const JWT_BEARER_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";

#[derive(Debug, Error)]
pub enum ClaudeError {
    #[error("the Claude API URLs could not be built from {base_url}")]
    InvalidBaseUrl { base_url: Url },

    #[error("the HTTP client could not be created")]
    Client(#[source] reqwest::Error),

    #[error("the identity token file {path} could not be read")]
    IdentityTokenFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("the identity token file {path} is empty")]
    EmptyIdentityTokenFile { path: PathBuf },

    #[error("the request to exchange the identity token failed")]
    TokenExchangeTransport(#[source] reqwest::Error),

    #[error("the identity token exchange responded with HTTP {status}, {error_type}: {message}")]
    TokenExchangeStatus {
        status: StatusCode,
        error_type: String,
        message: String,
    },

    #[error("the identity token exchange response could not be read")]
    TokenExchangeDecode(#[source] reqwest::Error),

    #[error("the request to the Messages API failed after {attempts} attempts")]
    Transport {
        attempts: u32,
        #[source]
        source: reqwest::Error,
    },

    #[error("the Messages API responded with HTTP {status}, {error_type}: {message}")]
    Status {
        status: StatusCode,
        error_type: String,
        message: String,
    },

    #[error("the Messages API response could not be read")]
    Decode(#[source] reqwest::Error),

    #[error("Claude stopped with stop_reason {stop_reason:?}, not end_turn")]
    UnexpectedStop { stop_reason: Option<StopReason> },

    #[error("Claude's response had no text")]
    EmptyText,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    StopSequence,
    ToolUse,
    PauseTurn,
    Refusal,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize)]
struct MessagesRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    system: &'a str,
    messages: [UserMessage; 1],
    output_config: OutputConfig,
}

#[derive(Serialize)]
struct UserMessage {
    role: Role,
    content: String,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Role {
    User,
}

#[derive(Serialize)]
struct OutputConfig {
    effort: Effort,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Effort {
    Low,
}

#[derive(Deserialize)]
struct MessagesResponse {
    content: Vec<ContentBlock>,
    stop_reason: Option<StopReason>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ContentBlock {
    Text {
        text: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct ErrorResponse {
    error: ErrorDetail,
}

/// The API's own description of a failed request, shown in the log as it is.
#[derive(Deserialize)]
struct ErrorDetail {
    #[serde(rename = "type")]
    error_type: String,
    message: String,
}

/// An OAuth error body (RFC 6749 section 5.2), which the token endpoint may return.
#[derive(Deserialize)]
struct OAuthErrorResponse {
    error: String,
    error_description: Option<String>,
}

/// The `jwt-bearer` grant request of Workload Identity Federation (RFC 7523).
#[derive(Serialize)]
struct TokenRequest<'a> {
    grant_type: &'a str,
    assertion: &'a str,
    federation_rule_id: &'a str,
    organization_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_account_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace_id: Option<&'a str>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
}

/// How each Messages API request is authenticated.
enum RequestAuth {
    ApiKey(String),
    Bearer(String),
}

/// Calls the Claude Messages API over HTTP. There is no official Anthropic SDK for Rust.
pub struct ClaudeClient {
    http: reqwest::Client,
    messages_url: Url,
    auth: RequestAuth,
}

impl ClaudeClient {
    /// Creates a client for `credentials`. With Workload Identity Federation, it exchanges the
    /// identity token for an access token first, once: the token outlives a release's requests.
    pub async fn connect(
        base_url: &Url,
        credentials: Credentials,
        timeout: Duration,
    ) -> Result<Self, ClaudeError> {
        let messages_url = build_api_url(base_url, ["v1", "messages"])?;
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(ClaudeError::Client)?;
        let auth = match credentials {
            Credentials::ApiKey(api_key) => RequestAuth::ApiKey(api_key),
            Credentials::AuthToken(token) => RequestAuth::Bearer(token),
            Credentials::Federation(federation) => {
                let token_url = build_api_url(base_url, ["v1", "oauth", "token"])?;
                RequestAuth::Bearer(exchange_identity_token(&http, token_url, &federation).await?)
            }
        };
        Ok(Self {
            http,
            messages_url,
            auth,
        })
    }

    /// Asks Claude to write the release notes for `commits`.
    pub async fn write_release_notes(&self, commits: &[Commit]) -> Result<String, ClaudeError> {
        let request = MessagesRequest {
            model: MODEL,
            max_tokens: MAX_TOKENS,
            system: prompt::SYSTEM_PROMPT,
            messages: [UserMessage {
                role: Role::User,
                content: prompt::render_commits(commits),
            }],
            output_config: OutputConfig {
                effort: Effort::Low,
            },
        };
        let response = self.send_with_retries(&request).await?;
        let message: MessagesResponse = response.json().await.map_err(ClaudeError::Decode)?;
        read_notes(message)
    }

    async fn send_with_retries(
        &self,
        request: &MessagesRequest<'_>,
    ) -> Result<reqwest::Response, ClaudeError> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let builder = self
                .http
                .post(self.messages_url.clone())
                .header("anthropic-version", API_VERSION)
                .json(request);
            let result = match &self.auth {
                RequestAuth::ApiKey(api_key) => builder.header("x-api-key", api_key),
                RequestAuth::Bearer(token) => builder.bearer_auth(token),
            }
            .send()
            .await;
            let can_retry = attempt <= MAX_RETRIES;
            match result {
                Ok(response) if response.status().is_success() => return Ok(response),
                Ok(response) if can_retry && is_retryable_status(response.status()) => {
                    let delay = retry_delay(response.headers(), attempt);
                    log::warn!(
                        "The Messages API responded with HTTP {status}; retrying in {seconds} s.",
                        status = response.status(),
                        seconds = delay.as_secs()
                    );
                    tokio::time::sleep(delay).await;
                }
                Ok(response) => return Err(read_status_error(response).await),
                Err(error) if can_retry && (error.is_timeout() || error.is_connect()) => {
                    let delay = backoff_delay(attempt);
                    log::warn!(
                        "The request to the Messages API failed ({error}); retrying in {seconds} s.",
                        seconds = delay.as_secs()
                    );
                    tokio::time::sleep(delay).await;
                }
                Err(source) => {
                    return Err(ClaudeError::Transport {
                        attempts: attempt,
                        source,
                    });
                }
            }
        }
    }
}

fn build_api_url<const N: usize>(base_url: &Url, segments: [&str; N]) -> Result<Url, ClaudeError> {
    let mut url = base_url.clone();
    url.path_segments_mut()
        .map_err(|_| ClaudeError::InvalidBaseUrl {
            base_url: base_url.clone(),
        })?
        .pop_if_empty()
        .extend(segments);
    Ok(url)
}

/// Exchanges the CI provider's identity token for a short-lived access token. It is not retried:
/// an identity token with a `jti` claim can be exchanged only once.
async fn exchange_identity_token(
    http: &reqwest::Client,
    token_url: Url,
    federation: &Federation,
) -> Result<String, ClaudeError> {
    let assertion = read_identity_token(&federation.identity_token)?;
    let request = TokenRequest {
        grant_type: JWT_BEARER_GRANT_TYPE,
        assertion: &assertion,
        federation_rule_id: &federation.rule_id,
        organization_id: &federation.organization_id,
        service_account_id: federation.service_account_id.as_deref(),
        workspace_id: federation.workspace_id.as_deref(),
    };
    let response = http
        .post(token_url)
        .json(&request)
        .send()
        .await
        .map_err(ClaudeError::TokenExchangeTransport)?;

    if !response.status().is_success() {
        let (status, error_type, message) = read_error_detail(response).await;
        return Err(ClaudeError::TokenExchangeStatus {
            status,
            error_type,
            message,
        });
    }

    let token: TokenResponse = response
        .json()
        .await
        .map_err(ClaudeError::TokenExchangeDecode)?;
    log::info!("Exchanged the identity token for a Claude API access token.");
    Ok(token.access_token)
}

fn read_identity_token(identity_token: &IdentityToken) -> Result<String, ClaudeError> {
    let path = match identity_token {
        IdentityToken::Value(token) => return Ok(token.trim().to_owned()),
        IdentityToken::File(path) => path,
    };
    let token = std::fs::read_to_string(path)
        .map_err(|source| ClaudeError::IdentityTokenFile {
            path: path.clone(),
            source,
        })?
        .trim()
        .to_owned();
    if token.is_empty() {
        return Err(ClaudeError::EmptyIdentityTokenFile { path: path.clone() });
    }
    Ok(token)
}

fn is_retryable_status(status: StatusCode) -> bool {
    status == StatusCode::REQUEST_TIMEOUT
        || status == StatusCode::TOO_MANY_REQUESTS
        || status.is_server_error()
}

fn retry_delay(headers: &HeaderMap, attempt: u32) -> Duration {
    let retry_after = headers
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(Duration::from_secs);
    match retry_after {
        Some(delay) => delay.min(MAX_RETRY_DELAY),
        None => backoff_delay(attempt),
    }
}

fn backoff_delay(attempt: u32) -> Duration {
    Duration::from_secs(1 << (attempt - 1)).min(MAX_RETRY_DELAY)
}

async fn read_status_error(response: reqwest::Response) -> ClaudeError {
    let (status, error_type, message) = read_error_detail(response).await;
    ClaudeError::Status {
        status,
        error_type,
        message,
    }
}

/// The status, error type and message of a failed response, from the Claude API's error body, an
/// OAuth error body, or the start of the raw body.
async fn read_error_detail(response: reqwest::Response) -> (StatusCode, String, String) {
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if let Ok(parsed) = serde_json::from_str::<ErrorResponse>(&body) {
        return (status, parsed.error.error_type, parsed.error.message);
    }
    if let Ok(parsed) = serde_json::from_str::<OAuthErrorResponse>(&body) {
        return (
            status,
            parsed.error,
            parsed.error_description.unwrap_or_default(),
        );
    }
    let preview = body.chars().take(ERROR_BODY_PREVIEW_LENGTH).collect();
    (status, "unparsed".to_owned(), preview)
}

fn read_notes(message: MessagesResponse) -> Result<String, ClaudeError> {
    if message.stop_reason != Some(StopReason::EndTurn) {
        return Err(ClaudeError::UnexpectedStop {
            stop_reason: message.stop_reason,
        });
    }

    let text = message
        .content
        .into_iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text),
            ContentBlock::Other => None,
        })
        .collect::<String>()
        .trim()
        .to_owned();

    if text.is_empty() {
        return Err(ClaudeError::EmptyText);
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_api_urls_from_a_base_url_with_or_without_a_trailing_slash() {
        let plain = Url::parse("https://api.anthropic.com").unwrap();
        let with_path = Url::parse("http://127.0.0.1:8080/proxy/").unwrap();

        assert_eq!(
            build_api_url(&plain, ["v1", "messages"]).unwrap().as_str(),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            build_api_url(&with_path, ["v1", "oauth", "token"])
                .unwrap()
                .as_str(),
            "http://127.0.0.1:8080/proxy/v1/oauth/token"
        );
    }

    #[test]
    fn caps_retry_after_and_backs_off_without_it() {
        let mut headers = HeaderMap::new();
        assert_eq!(retry_delay(&headers, 1), Duration::from_secs(1));
        assert_eq!(retry_delay(&headers, 2), Duration::from_secs(2));

        headers.insert(RETRY_AFTER, "600".parse().unwrap());
        assert_eq!(retry_delay(&headers, 1), MAX_RETRY_DELAY);
    }
}

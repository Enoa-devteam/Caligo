//! Developer SDK over the shared OneBot action layer.
//!
//! Every call goes over HTTP to an existing per-account OneBot endpoint and is
//! validated against the same [`ACTION_REGISTRY`] and dispatched by the same
//! daemon handler used by management, WebSocket, SSE and MCP entries. The SDK
//! has no native, bridge or QQ access path of its own.

use crate::onebot::{resolve_action, ActionDefinition, ACTION_REGISTRY};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use url::{Host, Url};

/// Mirrors the normal OneBot HTTP request cap so SDK calls cannot silently
/// construct bodies the server would reject with a generic transport error.
pub const SDK_MAX_REQUEST_BYTES: usize = 12 * 1024 * 1024;
/// Bounded response read (media downloads can be several MiB; everything else
/// is far smaller).
pub const SDK_MAX_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
const SDK_DEFAULT_TIMEOUT: Duration = Duration::from_secs(35);
const SDK_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// SDK failures never carry the bearer token or private token-file content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdkError {
    InvalidBaseUrl,
    NonLoopbackEndpoint,
    InvalidToken,
    TokenFileUnavailable,
    UnsupportedAction,
    InvalidParams,
    RequestTooLarge,
    RequestFailed,
    HttpStatus(u16),
    ResponseTooLarge,
    InvalidResponse,
}

impl fmt::Display for SdkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBaseUrl => f.write_str("SDK base URL must be an http(s) origin"),
            Self::NonLoopbackEndpoint => {
                f.write_str("SDK base URL must point to a loopback Caligo endpoint")
            }
            Self::InvalidToken => {
                f.write_str("SDK bearer token must be exactly 64 hexadecimal characters")
            }
            Self::TokenFileUnavailable => f.write_str("SDK token file could not be read"),
            Self::UnsupportedAction => {
                f.write_str("action is absent from the shared OneBot action registry")
            }
            Self::InvalidParams => f.write_str("action params must be a JSON object"),
            Self::RequestTooLarge => f.write_str("action request exceeds the OneBot HTTP body cap"),
            Self::RequestFailed => f.write_str("action request failed before a response arrived"),
            Self::HttpStatus(code) => write!(f, "action endpoint returned HTTP status {code}"),
            Self::ResponseTooLarge => f.write_str("action response exceeded the SDK response cap"),
            Self::InvalidResponse => f.write_str("action response did not match the OneBot shape"),
        }
    }
}

impl std::error::Error for SdkError {}

/// OneBot action response returned by the shared action layer.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct ActionReply {
    pub status: String,
    pub retcode: i32,
    #[serde(default)]
    pub data: Value,
    #[serde(default)]
    pub echo: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wording: Option<String>,
}

impl ActionReply {
    /// Confirmed synchronous success (`ok` / retcode 0). Async acceptance and
    /// unknown delivery results are deliberately not success.
    pub fn is_ok(&self) -> bool {
        self.status == "ok" && self.retcode == 0
    }

    /// Accepted asynchronously (`async` / retcode 1); final delivery remains
    /// governed by the existing receipt/unknown contract.
    pub fn is_async(&self) -> bool {
        self.status == "async" && self.retcode == 1
    }

    pub fn is_failed(&self) -> bool {
        self.status == "failed"
    }
}

/// Loopback OneBot HTTP client. Construction rejects non-loopback origins so
/// an account bearer token cannot be sent to an arbitrary network host.
pub struct OneBotClient {
    endpoint: String,
    token: String,
    agent: ureq::Agent,
}

impl OneBotClient {
    pub fn new(base_url: &str, token: &str) -> Result<Self, SdkError> {
        let url = Url::parse(base_url).map_err(|_| SdkError::InvalidBaseUrl)?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !matches!(url.path(), "" | "/")
        {
            return Err(SdkError::InvalidBaseUrl);
        }
        let loopback = match url.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            Some(Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
            None => false,
        };
        if !loopback {
            return Err(SdkError::NonLoopbackEndpoint);
        }
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(SdkError::InvalidToken);
        }
        let origin = url.origin().ascii_serialization();
        Ok(Self {
            endpoint: format!("{origin}/"),
            token: token.to_string(),
            agent: agent(SDK_DEFAULT_TIMEOUT),
        })
    }

    /// Load a 64-hex account token from a private `auth.token` file. Surrounding
    /// ASCII whitespace is ignored; the file is read with a strict size cap.
    pub fn from_token_file(base_url: &str, path: impl AsRef<Path>) -> Result<Self, SdkError> {
        let mut file = File::open(path).map_err(|_| SdkError::TokenFileUnavailable)?;
        let mut bytes = Vec::with_capacity(70);
        file.by_ref()
            .take(129)
            .read_to_end(&mut bytes)
            .map_err(|_| SdkError::TokenFileUnavailable)?;
        if bytes.len() > 128 {
            return Err(SdkError::TokenFileUnavailable);
        }
        let token = std::str::from_utf8(&bytes)
            .map_err(|_| SdkError::TokenFileUnavailable)?
            .trim();
        Self::new(base_url, token)
    }

    /// Shared `ACTION_REGISTRY` declarations exposed by this SDK.
    pub fn actions() -> &'static [ActionDefinition] {
        ACTION_REGISTRY
    }

    /// Resolve one action through the shared registry without network I/O.
    pub fn action(name: &str) -> Option<&'static ActionDefinition> {
        resolve_action(name)
    }

    pub fn call(&self, action: &str, params: &Value) -> Result<ActionReply, SdkError> {
        self.call_with_echo(action, params, Value::Null)
    }

    pub fn call_with_echo(
        &self,
        action: &str,
        params: &Value,
        echo: Value,
    ) -> Result<ActionReply, SdkError> {
        if resolve_action(action).is_none() {
            return Err(SdkError::UnsupportedAction);
        }
        if !params.is_object() {
            return Err(SdkError::InvalidParams);
        }
        let body = serde_json::to_vec(&json!({
            "action": action,
            "params": params,
            "echo": echo,
        }))
        .map_err(|_| SdkError::InvalidParams)?;
        if body.len() > SDK_MAX_REQUEST_BYTES {
            return Err(SdkError::RequestTooLarge);
        }
        let request = self
            .agent
            .post(&self.endpoint)
            .header("Content-Type", "application/json")
            .header("Authorization", format!("Bearer {}", self.token));
        let mut response = match request.send(body.as_slice()) {
            Ok(response) => response,
            Err(ureq::Error::StatusCode(code)) => return Err(SdkError::HttpStatus(code)),
            Err(ureq::Error::BodyExceedsLimit(_)) => return Err(SdkError::ResponseTooLarge),
            Err(_) => return Err(SdkError::RequestFailed),
        };
        if !(200..300).contains(&response.status().as_u16()) {
            return Err(SdkError::HttpStatus(response.status().as_u16()));
        }
        let body = match response
            .body_mut()
            .with_config()
            .limit(SDK_MAX_RESPONSE_BYTES + 1)
            .read_to_vec()
        {
            Ok(body) => body,
            Err(ureq::Error::BodyExceedsLimit(_)) => return Err(SdkError::ResponseTooLarge),
            Err(_) => return Err(SdkError::RequestFailed),
        };
        if body.len() as u64 > SDK_MAX_RESPONSE_BYTES {
            return Err(SdkError::ResponseTooLarge);
        }
        let reply: ActionReply =
            serde_json::from_slice(&body).map_err(|_| SdkError::InvalidResponse)?;
        if !matches!(reply.status.as_str(), "ok" | "async" | "failed") {
            return Err(SdkError::InvalidResponse);
        }
        Ok(reply)
    }
}

impl fmt::Debug for OneBotClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OneBotClient")
            .field("endpoint", &self.endpoint)
            .field("token", &"<redacted>")
            .finish()
    }
}

fn agent(timeout: Duration) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    ureq::Agent::config_builder()
        .timeout_connect(Some(SDK_CONNECT_TIMEOUT))
        .timeout_global(Some(timeout))
        .timeout_per_read(Some(timeout))
        .timeout_per_write(Some(timeout))
        .tls_config(tls)
        .build()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn endpoint_and_token_contracts_are_enforced_without_leaking_tokens() {
        assert!(OneBotClient::new("http://127.0.0.1:5700", TOKEN).is_ok());
        assert!(OneBotClient::new("http://[::1]:5700/", TOKEN).is_ok());
        assert!(OneBotClient::new("http://localhost:5700", TOKEN).is_ok());
        assert_eq!(
            OneBotClient::new("http://192.0.2.10:5700", TOKEN).unwrap_err(),
            SdkError::NonLoopbackEndpoint
        );
        assert_eq!(
            OneBotClient::new("http://example.com:5700", TOKEN).unwrap_err(),
            SdkError::NonLoopbackEndpoint
        );
        assert_eq!(
            OneBotClient::new("http://user@127.0.0.1:5700", TOKEN).unwrap_err(),
            SdkError::InvalidBaseUrl
        );
        assert_eq!(
            OneBotClient::new("http://127.0.0.1:5700/api", TOKEN).unwrap_err(),
            SdkError::InvalidBaseUrl
        );
        assert_eq!(
            OneBotClient::new("http://127.0.0.1:5700", "short").unwrap_err(),
            SdkError::InvalidToken
        );
        let client = OneBotClient::new("http://127.0.0.1:5700", TOKEN).unwrap();
        let debug = format!("{client:?}");
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains(TOKEN));
        assert_eq!(OneBotClient::actions(), ACTION_REGISTRY);
        assert_eq!(
            OneBotClient::action("get_version_info").unwrap().name,
            "get_version_info"
        );
        assert!(OneBotClient::action("not_registered").is_none());
    }

    #[test]
    fn token_file_loader_is_bounded_and_rejects_bad_credentials() {
        let dir = std::env::temp_dir().join(format!(
            "caligo-sdk-token-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("auth.token");
        std::fs::write(&good, format!("{TOKEN}\r\n")).unwrap();
        assert!(OneBotClient::from_token_file("http://127.0.0.1:5700", &good).is_ok());
        let bad = dir.join("bad.token");
        std::fs::write(&bad, "not-a-token").unwrap();
        assert_eq!(
            OneBotClient::from_token_file("http://127.0.0.1:5700", &bad).unwrap_err(),
            SdkError::InvalidToken
        );
        let huge = dir.join("huge.token");
        std::fs::write(&huge, vec![b'a'; 4096]).unwrap();
        assert_eq!(
            OneBotClient::from_token_file("http://127.0.0.1:5700", &huge).unwrap_err(),
            SdkError::TokenFileUnavailable
        );
        assert_eq!(
            OneBotClient::from_token_file("http://127.0.0.1:5700", dir.join("missing.token"))
                .unwrap_err(),
            SdkError::TokenFileUnavailable
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}

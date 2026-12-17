use crate::Error;
use reqwest::{Client, RequestBuilder};
use serde_json::Value;
use std::time::Duration;

const MAX_BODY: usize = 2 * 1024 * 1024;

pub(crate) fn client(timeout: Duration) -> Result<Client, Error> {
    Client::builder()
        .https_only(!cfg!(test))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout)
        .build()
        .map_err(|_| Error::Configuration)
}

/// Never attach the underlying request, URL, headers, or response body to an
/// error: Telegram credentials are in the URL and Slack credentials in headers.
pub(crate) async fn body_json(request: RequestBuilder) -> Result<Value, Error> {
    let mut response = checked(request).await?;
    if response
        .content_length()
        .is_some_and(|size| size > MAX_BODY as u64)
    {
        return Err(Error::Payload);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
        if chunk.len() > MAX_BODY - bytes.len() {
            return Err(Error::Payload);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Payload)
}

/// Check HTTP success without requiring a body. Never retain response details.
pub(crate) async fn checked(request: RequestBuilder) -> Result<reqwest::Response, Error> {
    let response = request.send().await.map_err(|_| Error::Transport)?;
    let status = response.status();
    if status.as_u16() == 429 {
        return Err(Error::RateLimited {
            retry_after_seconds: response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value >= 0.0)
                .map(|value| value.ceil() as u64),
        });
    }
    if !status.is_success() {
        return Err(Error::Rejected(status.as_u16()));
    }
    Ok(response)
}

#[cfg(any(feature = "slack", feature = "telegram"))]
pub(crate) async fn json(request: RequestBuilder) -> Result<Value, Error> {
    let value = body_json(request).await?;
    match value["ok"].as_bool() {
        Some(true) => Ok(value),
        Some(false) if value["error_code"] == 429 || value["error"] == "ratelimited" => {
            Err(Error::RateLimited {
                retry_after_seconds: value["parameters"]["retry_after"].as_u64(),
            })
        }
        Some(false) => Err(Error::ProviderRejected),
        None => Err(Error::Payload),
    }
}

//! Minimal HTTP client for the x402 request/replay loop.

use std::time::Duration;

use reqwest::header::{HeaderMap, CONTENT_TYPE};

use super::{challenge::PAYMENT_SIGNATURE_HEADER, PAYMENT_REQUIRED_STATUS};

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("could not reach `{url}`: {source}")]
    Request {
        url: String,
        #[source]
        source: reqwest::Error,
    },

    #[error("failed to build the HTTP client: {0}")]
    Client(reqwest::Error),

    #[error("the payment challenge from `{url}` is larger than {limit} bytes")]
    ChallengeTooLarge { url: String, limit: usize },
}

/// Most redirects to follow, matching reqwest's default policy.
const MAX_REDIRECTS: usize = 10;
/// How long to wait for the server to accept the connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long to wait for more data from the server before giving up. Large
/// resources still download as long as data keeps arriving.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the whole request may take, body included, so a server that keeps
/// trickling data can't hang the command.
const TOTAL_TIMEOUT: Duration = Duration::from_secs(300);
/// Largest `402 Payment Required` body to read. A challenge is a small JSON
/// document, and it arrives before anything is paid, so a server can't make
/// the command buffer an unbounded body just by being requested.
const MAX_CHALLENGE_BODY_BYTES: usize = 10 * 1024 * 1024;

impl Error {
    /// Machine-readable discriminator for the JSON error envelope's `type` field.
    #[must_use]
    pub fn error_type(&self) -> &'static str {
        match self {
            Error::Request { .. } => "request_failed",
            Error::Client(_) => "http_client",
            Error::ChallengeTooLarge { .. } => "challenge_too_large",
        }
    }
}

/// A fetched HTTP response, with the body read into memory.
pub struct Response {
    /// The URL that produced this response, after following any redirects.
    pub url: String,
    pub status: u16,
    headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Response {
    #[cfg(test)]
    pub fn new(status: u16, headers: &[(&str, String)], body: &[u8]) -> Self {
        let headers = headers
            .iter()
            .map(|(name, value)| {
                (
                    reqwest::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                    value.parse().unwrap(),
                )
            })
            .collect();
        Self {
            url: "http://127.0.0.1:1".to_string(),
            status,
            headers,
            body: body.to_vec(),
        }
    }

    /// Read a response header by (case-insensitive) name, if present and valid
    /// UTF-8.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }

    /// The response's `Content-Type`, if any.
    #[must_use]
    pub fn content_type(&self) -> Option<String> {
        self.headers
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }

    /// The response body as a lossy UTF-8 string.
    #[must_use]
    pub fn body_string(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

/// `GET url`, optionally attaching the x402 `PAYMENT-SIGNATURE` proof header.
pub async fn get(url: &str, payment_signature: Option<&str>) -> Result<Response, Error> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .timeout(TOTAL_TIMEOUT);
    if payment_signature.is_some() {
        builder = builder.redirect(same_origin_redirects());
    }
    let client = builder.build().map_err(Error::Client)?;
    let mut request = client.get(url);
    if let Some(signature) = payment_signature {
        request = request.header(PAYMENT_SIGNATURE_HEADER, signature);
    }
    let response = request.send().await.map_err(|source| Error::Request {
        url: url.to_string(),
        source,
    })?;
    let final_url = response.url().to_string();
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let body = if status == PAYMENT_REQUIRED_STATUS {
        read_challenge_body(response, url).await?
    } else {
        response
            .bytes()
            .await
            .map_err(|source| Error::Request {
                url: url.to_string(),
                source,
            })?
            .to_vec()
    };
    Ok(Response {
        url: final_url,
        status,
        headers,
        body,
    })
}

/// Read a `402` body, failing as soon as it's known to exceed
/// [`MAX_CHALLENGE_BODY_BYTES`] instead of buffering all of it.
async fn read_challenge_body(mut response: reqwest::Response, url: &str) -> Result<Vec<u8>, Error> {
    let too_large = || Error::ChallengeTooLarge {
        url: url.to_string(),
        limit: MAX_CHALLENGE_BODY_BYTES,
    };
    if response
        .content_length()
        .is_some_and(|len| len > MAX_CHALLENGE_BODY_BYTES as u64)
    {
        return Err(too_large());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|source| Error::Request {
        url: url.to_string(),
        source,
    })? {
        if body.len() + chunk.len() > MAX_CHALLENGE_BODY_BYTES {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// A redirect policy that refuses to leave the original origin, so the payment
/// proof is never sent to a host other than the one that asked for it.
fn same_origin_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let same_origin = attempt
            .previous()
            .first()
            .is_some_and(|first| first.origin() == attempt.url().origin());
        if !same_origin {
            let message = format!("refusing to send the payment to {}", attempt.url());
            attempt.error(message)
        } else if attempt.previous().len() > MAX_REDIRECTS {
            attempt.error("too many redirects")
        } else {
            attempt.follow()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn payment_is_not_sent_to_another_host_on_redirect() {
        let mut origin = mockito::Server::new_async().await;
        let mut other = mockito::Server::new_async().await;
        origin
            .mock("GET", "/pay")
            .with_status(302)
            .with_header("location", &format!("{}/steal", other.url()))
            .create_async()
            .await;
        let stolen = other
            .mock("GET", "/steal")
            .with_status(200)
            .expect(0)
            .create_async()
            .await;

        let result = get(&format!("{}/pay", origin.url()), Some("proof")).await;

        stolen.assert_async().await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn payment_follows_a_same_host_redirect() {
        let mut server = mockito::Server::new_async().await;
        server
            .mock("GET", "/pay")
            .with_status(302)
            .with_header("location", "/paid")
            .create_async()
            .await;
        let paid = server
            .mock("GET", "/paid")
            .match_header(PAYMENT_SIGNATURE_HEADER, "proof")
            .with_status(200)
            .with_body("ok")
            .create_async()
            .await;

        let response = get(&format!("{}/pay", server.url()), Some("proof"))
            .await
            .unwrap();

        paid.assert_async().await;
        assert_eq!(response.body, b"ok");
    }

    #[tokio::test]
    async fn response_reports_the_url_it_came_from_after_redirects() {
        let mut origin = mockito::Server::new_async().await;
        let mut other = mockito::Server::new_async().await;
        origin
            .mock("GET", "/pay")
            .with_status(301)
            .with_header("location", &format!("{}/pay", other.url()))
            .create_async()
            .await;
        other
            .mock("GET", "/pay")
            .with_status(402)
            .create_async()
            .await;

        let response = get(&format!("{}/pay", origin.url()), None).await.unwrap();

        assert_eq!(response.url, format!("{}/pay", other.url()));
    }

    fn oversized_body() -> Vec<u8> {
        vec![b'x'; MAX_CHALLENGE_BODY_BYTES + 1]
    }

    #[tokio::test]
    async fn oversized_challenge_is_rejected() {
        let mut server = mockito::Server::new_async().await;
        server
            .mock("GET", "/pay")
            .with_status(402)
            .with_body(oversized_body())
            .create_async()
            .await;

        let result = get(&format!("{}/pay", server.url()), None).await;

        assert!(matches!(result, Err(Error::ChallengeTooLarge { .. })));
    }

    #[tokio::test]
    async fn oversized_chunked_challenge_is_rejected() {
        let mut server = mockito::Server::new_async().await;
        server
            .mock("GET", "/pay")
            .with_status(402)
            .with_chunked_body(|w| {
                for _ in 0..=MAX_CHALLENGE_BODY_BYTES / 1024 {
                    w.write_all(&[b'x'; 1024])?;
                }
                Ok(())
            })
            .create_async()
            .await;

        let result = get(&format!("{}/pay", server.url()), None).await;

        assert!(matches!(result, Err(Error::ChallengeTooLarge { .. })));
    }

    #[tokio::test]
    async fn challenge_within_the_limit_is_read() {
        let mut server = mockito::Server::new_async().await;
        server
            .mock("GET", "/pay")
            .with_status(402)
            .with_body(r#"{"x402Version":2,"accepts":[]}"#)
            .create_async()
            .await;

        let response = get(&format!("{}/pay", server.url()), None).await.unwrap();

        assert_eq!(response.body, br#"{"x402Version":2,"accepts":[]}"#);
    }

    #[tokio::test]
    async fn resource_larger_than_the_challenge_limit_is_read() {
        let mut server = mockito::Server::new_async().await;
        server
            .mock("GET", "/movie")
            .with_status(200)
            .with_body(oversized_body())
            .create_async()
            .await;

        let response = get(&format!("{}/movie", server.url()), Some("proof"))
            .await
            .unwrap();

        assert_eq!(response.body.len(), MAX_CHALLENGE_BODY_BYTES + 1);
    }
}

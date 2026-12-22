use std::time::Duration;

use reqwest::{Client, Response};

use crate::{RetryConfig, retry_request};

#[derive(Debug, PartialEq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

impl HttpResponse {
    pub fn new(status: u16, body: String) -> Self {
        Self { status, body }
    }
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Limit for each attempt, including reading the body
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BODY_BYTES: usize = 10 * 1024 * 1024;

pub struct HttpClient {
    url: String,
    request_timeout: Duration,
    max_body_bytes: usize,
}

impl HttpClient {
    pub fn new(url: &str) -> Self {
        HttpClient {
            url: url.into(),
            request_timeout: REQUEST_TIMEOUT,
            max_body_bytes: MAX_BODY_BYTES,
        }
    }

    pub async fn get_text_from_url(&self) -> Result<HttpResponse, HttpClientError> {
        let retry_config = RetryConfig {
            max_retries: 5,
            base_delay: Duration::from_millis(200),
            ..Default::default()
        };
        let client = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(self.request_timeout)
            // The `Referer` header would pass the API key on to wherever we are redirected
            .referer(false)
            // Never let a redirect downgrade HTTPS to HTTP
            .https_only(self.url.starts_with("https://"))
            .build()
            .map_err(|e| {
                eprintln!("Unable to create HTTP client: {:#?}.", e);
                HttpClientError::RequestError
            })?;
        let http_request = || client.get(&self.url).send();

        match retry_request(http_request, retry_config).await {
            Ok(res) => {
                let res_status = res.status().as_u16();

                if res_status >= 400 {
                    eprintln!("HTTP request returned error status: {}.", res_status);
                    return Err(HttpClientError::RequestError);
                }

                let res_body = self.read_body(res).await?;
                if res_body.is_empty() {
                    eprintln!("HTTP response body is empty.");
                    Err(HttpClientError::ResponseBodyError)
                } else {
                    Ok(HttpResponse::new(res_status, res_body))
                }
            }
            Err(e) => {
                eprintln!("HTTP request error after maximum retries: {:#?}.", e);
                Err(HttpClientError::RequestError)
            }
        }
    }

    /// Reads the body in chunks, so an oversized response is dropped before it fills memory
    async fn read_body(&self, mut res: Response) -> Result<String, HttpClientError> {
        let mut body = Vec::new();

        while let Some(chunk) = res.chunk().await.map_err(|e| {
            eprintln!("HTTP response body error: {:#?}.", e.without_url());
            HttpClientError::ResponseBodyError
        })? {
            if body.len() + chunk.len() > self.max_body_bytes {
                eprintln!(
                    "HTTP response body is larger than {} bytes.",
                    self.max_body_bytes
                );
                return Err(HttpClientError::ResponseBodyError);
            }
            body.extend_from_slice(&chunk);
        }

        Ok(String::from_utf8_lossy(&body).into_owned())
    }
}

#[derive(PartialEq, Debug)]
pub enum HttpClientError {
    RequestError,
    ResponseBodyError,
}

#[cfg(test)]
mod tests {
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    use super::*;

    async fn setup_mock_server(
        expected_http_status: u16,
        expected_times_called: u64,
    ) -> MockServer {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/get"))
            .respond_with(ResponseTemplate::new(expected_http_status).set_body_string("Hello"))
            .expect(expected_times_called)
            .mount(&mock_server)
            .await;

        mock_server
    }

    #[tokio::test]
    async fn basic_http_access_test() {
        let mock_server = setup_mock_server(200, 1).await;
        let endpoint = format!("{}/get", &mock_server.uri());

        let http_response = HttpClient::new(&endpoint).get_text_from_url().await;
        assert!(http_response.is_ok());
        let http_response = http_response.unwrap();

        assert_eq!(200, http_response.status);
    }

    #[tokio::test]
    async fn http_client_bad_endpoint() {
        let mock_server = setup_mock_server(404, 1).await;
        let endpoint = format!("{}/get", &mock_server.uri());

        let http_response = HttpClient::new(&endpoint).get_text_from_url().await;
        assert!(http_response.is_err());
        let http_response = http_response.unwrap_err();
        assert_eq!(http_response, HttpClientError::RequestError);
    }

    #[tokio::test]
    async fn http_client_server_error() {
        let mock_server = setup_mock_server(500, 5).await;
        let endpoint = format!("{}/get", &mock_server.uri());

        let http_response = HttpClient::new(&endpoint).get_text_from_url().await;

        assert!(http_response.is_err());
        let http_response_err = http_response.unwrap_err();
        assert_eq!(http_response_err, HttpClientError::RequestError);
    }

    #[tokio::test]
    async fn http_client_times_out_on_slow_server() {
        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(60)))
            .expect(5)
            .mount(&mock_server)
            .await;

        let mut client = HttpClient::new(&mock_server.uri());
        client.request_timeout = Duration::from_millis(100);

        let http_response =
            tokio::time::timeout(Duration::from_secs(20), client.get_text_from_url())
                .await
                .expect("the client should give up by itself");
        assert_eq!(http_response, Err(HttpClientError::RequestError));
    }

    #[tokio::test]
    async fn http_client_limits_body_size() {
        // The mock body is "Hello", which is 5 bytes
        let mock_server = setup_mock_server(200, 2).await;
        let mut client = HttpClient::new(&format!("{}/get", mock_server.uri()));

        client.max_body_bytes = 5;
        assert!(client.get_text_from_url().await.is_ok());

        client.max_body_bytes = 4;
        assert_eq!(
            client.get_text_from_url().await,
            Err(HttpClientError::ResponseBodyError)
        );
    }

    #[tokio::test]
    async fn http_client_redirect_does_not_leak_url() {
        let mock_server = setup_mock_server(200, 1).await;
        Mock::given(method("GET"))
            .and(path("/redirect"))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", "/get"))
            .mount(&mock_server)
            .await;

        let endpoint = format!("{}/redirect?api_key=SECRET123", mock_server.uri());
        assert!(HttpClient::new(&endpoint).get_text_from_url().await.is_ok());

        let requests = mock_server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 2);
        assert!(!requests[1].headers.contains_key("referer"));
    }

    #[tokio::test]
    async fn http_client_bad_protocol() {
        let http_response = HttpClient::new("htt://localhost").get_text_from_url().await;

        assert!(http_response.is_err());
        assert_eq!(http_response, Err(HttpClientError::RequestError));
    }

    #[tokio::test]
    async fn http_client_malformed_url() {
        let http_response = HttpClient::new("$^45fd456g*").get_text_from_url().await;

        assert!(http_response.is_err());
        assert_eq!(http_response, Err(HttpClientError::RequestError));
    }
}

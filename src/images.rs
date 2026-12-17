//! GET transport for GPUI Markdown images. WebKit handles its own networking.
use futures::future::BoxFuture;
use gpui::http_client::{AsyncBody, HttpClient, Method, Request, Response, Url, http::HeaderValue};

pub struct Client(reqwest::blocking::Client);

impl Client {
    pub fn new() -> Self {
        Self(
            reqwest::blocking::Client::builder()
                .user_agent("emacs-gpui")
                .build()
                .expect("HTTP client"),
        )
    }
}

impl HttpClient for Client {
    fn user_agent(&self) -> Option<&HeaderValue> {
        None
    }
    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(
        &self,
        req: Request<AsyncBody>,
    ) -> BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        let client = self.0.clone();
        let (parts, _) = req.into_parts();
        Box::pin(blocking::unblock(move || {
            anyhow::ensure!(
                parts.method == Method::GET,
                "Image client only supports GET"
            );
            let response = client
                .get(parts.uri.to_string())
                .headers(parts.headers)
                .send()?;
            let mut result = Response::builder().status(response.status());
            *result.headers_mut().unwrap() = response.headers().clone();
            Ok(result.body(response.bytes()?.into())?)
        }))
    }
}

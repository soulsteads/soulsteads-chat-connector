//! Keep the SDK's upload format and receipt parsing, but fence CDN failover.
use std::{cell::Cell, future::Future};
use whatsapp_rust::{
    http::{HttpClient, HttpRequest, HttpResponse, UreqHttpClient},
    wacore::{
        net::{StreamingHttpResponse, UploadBody},
        stats::HttpResourceReport,
    },
};

tokio::task_local! {
    static MEDIA_POST_SENT: Cell<bool>;
}

pub(super) async fn single_media_upload<F: Future>(operation: F) -> F::Output {
    MEDIA_POST_SENT.scope(Cell::new(false), operation).await
}

pub(super) struct LinkedDeviceHttp {
    ordinary: UreqHttpClient,
    media: UreqHttpClient,
}

impl Default for LinkedDeviceHttp {
    fn default() -> Self {
        let agent = ureq::config::Config::builder()
            .max_redirects(0)
            .build()
            .into();
        Self {
            ordinary: UreqHttpClient::new(),
            media: UreqHttpClient::with_agent(agent).with_max_body_bytes(64 * 1024),
        }
    }
}

#[async_trait::async_trait]
impl HttpClient for LinkedDeviceHttp {
    async fn execute(&self, request: HttpRequest) -> anyhow::Result<HttpResponse> {
        // Pinned SDK Client::upload awaits its buffered HTTP exchange in this
        // future. A bodyless resume check can precede the upload, but after
        // the body is dispatched even a resume check on another host is unsafe.
        match MEDIA_POST_SENT.try_with(|sent| {
            let already_sent = sent.get();
            if request.body.is_some() {
                sent.set(true);
            }
            already_sent
        }) {
            Ok(true) => anyhow::bail!("linked-device media upload attempt already used"),
            Ok(false) => {
                let response = self.media.execute(request).await?;
                // The SDK may decode a receipt-shaped 3xx body as success.
                anyhow::ensure!(
                    !(300..400).contains(&response.status_code),
                    "linked-device media exchange returned a redirect"
                );
                Ok(response)
            }
            Err(_) => self.ordinary.execute(request).await,
        }
    }

    fn supports_streaming(&self) -> bool {
        self.ordinary.supports_streaming()
    }

    fn execute_streaming(&self, request: HttpRequest) -> anyhow::Result<StreamingHttpResponse> {
        self.ordinary.execute_streaming(request)
    }

    fn supports_upload_streaming(&self) -> bool {
        MEDIA_POST_SENT.try_with(|_| ()).is_err() && self.ordinary.supports_upload_streaming()
    }

    fn execute_upload(
        &self,
        request: HttpRequest,
        body: UploadBody,
        content_length: u64,
    ) -> anyhow::Result<HttpResponse> {
        if MEDIA_POST_SENT.try_with(|_| ()).is_ok() {
            anyhow::bail!("linked-device media upload requires the bounded buffered path");
        }
        self.ordinary.execute_upload(request, body, content_length)
    }

    fn resource_report(&self) -> Option<HttpResourceReport> {
        self.ordinary.resource_report()
    }
}

#[cfg(test)]
mod tests;

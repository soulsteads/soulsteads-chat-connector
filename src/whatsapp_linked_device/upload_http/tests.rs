use super::*;
use axum::{Router, body::Bytes, http::StatusCode, routing::post};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

async fn cdn(status: StatusCode) -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let seen = Arc::new(AtomicUsize::new(0));
    let server = Router::new().route(
        "/upload",
        post({
            let seen = seen.clone();
            move |body: Bytes| {
                let seen = seen.clone();
                async move {
                    assert_eq!(body, "fixture bytes");
                    seen.fetch_add(1, Ordering::SeqCst);
                    (status, "fixture receipt")
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/upload", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    (url, seen, peer)
}

#[tokio::test]
async fn sdk_http_boundary_refuses_failover_after_an_ambiguous_upload() {
    let (first, first_hits, first_peer) = cdn(StatusCode::BAD_GATEWAY).await;
    let (second, second_hits, second_peer) = cdn(StatusCode::OK).await;
    let http = LinkedDeviceHttp::default();
    let request = |url: &str| HttpRequest::post(url).with_body("fixture bytes");
    single_media_upload(async {
        let receipt = http.execute(request(&first)).await.unwrap();
        assert_eq!(receipt.status_code, 502);
        // The pinned SDK treats 5xx as eligible for trying the next CDN host.
        // Even if the SDK asks, the guard must not forward a second exchange.
        assert!(http.execute(request(&second)).await.is_err());
    })
    .await;
    assert_eq!(first_hits.load(Ordering::SeqCst), 1);
    assert_eq!(second_hits.load(Ordering::SeqCst), 0);

    // A distinct host operation on the same session can still upload once.
    let receipt = single_media_upload(http.execute(request(&second)))
        .await
        .unwrap();
    assert_eq!(receipt.status_code, 200);
    assert_eq!(second_hits.load(Ordering::SeqCst), 1);
    first_peer.abort();
    second_peer.abort();
}

#[tokio::test]
async fn guarded_upload_does_not_return_a_redirect_as_a_receipt() {
    let (target, target_hits, target_peer) = cdn(StatusCode::OK).await;
    let location = target.clone();
    let server = Router::new().route(
        "/upload",
        post(move |body: Bytes| {
            let location = location.clone();
            async move {
                assert_eq!(body, "fixture bytes");
                (
                    StatusCode::TEMPORARY_REDIRECT,
                    [(axum::http::header::LOCATION, location)],
                    axum::Json(serde_json::json!({"url":"https://example.invalid/fixture","direct_path":"/fixture"})),
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let source = format!("http://{}/upload", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    let http = LinkedDeviceHttp::default();
    let request = |url: &str| HttpRequest::post(url).with_body("fixture bytes");
    let (redirect, failover) = single_media_upload(async {
        let redirect = http.execute(request(&source)).await;
        let failover = http.execute(request(&target)).await;
        (redirect, failover)
    })
    .await;
    peer.abort();
    target_peer.abort();
    assert_eq!(target_hits.load(Ordering::SeqCst), 0);
    assert!(failover.is_err());
    assert!(redirect.is_err(), "a redirect cannot confirm an upload");
}

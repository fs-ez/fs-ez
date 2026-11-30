//! Compression gzip des réponses PROPFIND annoncée par le client.

use std::io::Read;

use flate2::read::GzDecoder;

use super::support::*;
use crate::common::*;

fn gunzip(bytes: &[u8]) -> String {
    let mut decoder = GzDecoder::new(bytes);
    let mut decoded = String::new();
    decoder.read_to_string(&mut decoded).expect("gzip");
    decoded
}

fn with_encoding(request: Request<Body>, coding: &'static str) -> Request<Body> {
    let mut request = request;
    request.headers_mut().insert(
        header::ACCEPT_ENCODING,
        header::HeaderValue::from_static(coding),
    );
    request
}

#[tokio::test]
async fn propfind_gzip_sets_encoding_and_decodes() {
    let dav = setup().await;
    let router = dav.fixture.router();

    let response = send(
        &router,
        with_encoding(
            propfind("/dav/tags/work/All%20Files/", &dav.token, "1"),
            "gzip",
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::MULTI_STATUS);
    assert_eq!(header_string(&response, header::CONTENT_ENCODING), "gzip");
    assert!(response.headers().get(header::CONTENT_LENGTH).is_none());
    assert!(header_string(&response, header::VARY).contains("Accept-Encoding"));
    let body = gunzip(&body_bytes(response).await);
    assert!(body.contains("<D:multistatus"), "{body}");
    assert!(body.contains(&dav.alias), "{body}");
}

#[tokio::test]
async fn propfind_gzip_accepts_wildcard() {
    let dav = setup().await;
    let router = dav.fixture.router();

    let response = send(
        &router,
        with_encoding(propfind("/dav/", &dav.token, "0"), "*"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::MULTI_STATUS);
    assert_eq!(header_string(&response, header::CONTENT_ENCODING), "gzip");
    let body = gunzip(&body_bytes(response).await);
    assert!(body.contains("<D:multistatus"), "{body}");
}

#[tokio::test]
async fn propfind_without_encoding_stays_identity() {
    let dav = setup().await;
    let router = dav.fixture.router();

    let response = send(&router, propfind("/dav/", &dav.token, "0")).await;
    assert_eq!(response.status(), StatusCode::MULTI_STATUS);
    assert!(
        response.headers().get(header::CONTENT_ENCODING).is_none(),
        "encoding inattendu"
    );
    let body = body_text(response).await;
    assert!(body.contains("<D:multistatus"), "{body}");
}

#[tokio::test]
async fn gzip_is_skipped_on_error_status_and_other_methods() {
    let dav = setup().await;
    let router = dav.fixture.router();

    let response = send(
        &router,
        with_encoding(propfind("/dav/absent/", &dav.token, "1"), "gzip"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(
        response.headers().get(header::CONTENT_ENCODING).is_none(),
        "gzip sur erreur"
    );

    let response = send(
        &router,
        with_encoding(
            dav_request(
                Method::GET,
                &tag_file_uri(TAG, &dav.alias),
                &dav.token,
                Body::empty(),
            ),
            "gzip",
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers().get(header::CONTENT_ENCODING).is_none(),
        "gzip hors PROPFIND"
    );
    assert_eq!(body_text(response).await, "hello");
}

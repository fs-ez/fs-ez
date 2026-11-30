use std::io::Read;

use axum::body::{Body, to_bytes};
use flate2::read::GzDecoder;

use super::gzip;

#[tokio::test]
async fn gzip_round_trips_multiple_chunks() {
    let body = Body::from_stream(futures_util::stream::iter([
        Ok::<_, std::io::Error>(bytes::Bytes::from_static(b"<D:multistatus>")),
        Ok(bytes::Bytes::from_static(b"<D:response/>")),
        Ok(bytes::Bytes::from_static(b"</D:multistatus>")),
    ]));
    let compressed = to_bytes(gzip(body), 1024 * 1024).await.expect("corps");
    let mut decoder = GzDecoder::new(compressed.as_ref());
    let mut decoded = String::new();
    decoder.read_to_string(&mut decoded).expect("gzip");
    assert_eq!(decoded, "<D:multistatus><D:response/></D:multistatus>");
}

#[tokio::test]
async fn gzip_accepts_empty_body() {
    let compressed = to_bytes(gzip(Body::empty()), 1024).await.expect("corps");
    let mut decoder = GzDecoder::new(compressed.as_ref());
    let mut decoded = Vec::new();
    decoder.read_to_end(&mut decoded).expect("gzip");
    assert!(decoded.is_empty());
}

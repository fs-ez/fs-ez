use axum::http::{HeaderMap, HeaderValue, header};

use super::accepts_gzip;

fn headers(values: &[&str]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for value in values {
        map.append(
            header::ACCEPT_ENCODING,
            HeaderValue::from_str(value).expect("entête"),
        );
    }
    map
}

#[test]
fn accepts_gzip_tokens_and_wildcard() {
    assert!(accepts_gzip(&headers(&["gzip"])));
    assert!(accepts_gzip(&headers(&["deflate, gzip"])));
    assert!(accepts_gzip(&headers(&["GZIP"])));
    assert!(accepts_gzip(&headers(&["*"])));
    // Paramètres de qualité ignorés : `q=0` ne retire pas le codage.
    assert!(accepts_gzip(&headers(&["gzip;q=0"])));
}

#[test]
fn rejects_other_codings_and_missing_header() {
    assert!(!accepts_gzip(&HeaderMap::new()));
    assert!(!accepts_gzip(&headers(&["identity"])));
    assert!(!accepts_gzip(&headers(&["br, deflate"])));
    assert!(!accepts_gzip(&headers(&["x-gzip"])));
}

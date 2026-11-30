//! Compression gzip à la volée des réponses PROPFIND, `gvfs` annonce `Accept-Encoding: gzip`.

use axum::body::Body;
use bytes::Bytes;
use flate2::Compression;
use flate2::write::GzEncoder;
use futures_util::{StreamExt, stream};
use std::io::Write;

/// Encode le flux de données du corps en un seul flux gzip, sans bufferiser la réponse.
pub fn gzip(body: Body) -> Body {
    let inner = body.into_data_stream();
    let encoder = GzEncoder::new(Vec::new(), Compression::fast());
    Body::from_stream(stream::unfold(
        (inner, Some(encoder), false),
        |(mut inner, mut encoder, done)| async move {
            if done {
                return None;
            }
            loop {
                match inner.next().await {
                    Some(Ok(chunk)) => {
                        let gz = encoder.as_mut()?;
                        if let Err(error) = gz.write_all(&chunk) {
                            return Some((Err(axum::Error::new(error)), (inner, encoder, true)));
                        }
                        let out = std::mem::take(gz.get_mut());
                        if out.is_empty() {
                            continue;
                        }
                        return Some((Ok(Bytes::from(out)), (inner, encoder, done)));
                    }
                    Some(Err(error)) => {
                        return Some((Err(error), (inner, encoder, true)));
                    }
                    None => {
                        let gz = encoder.take()?;
                        return match gz.finish() {
                            Ok(out) if out.is_empty() => None,
                            Ok(out) => Some((Ok(Bytes::from(out)), (inner, None, true))),
                            Err(error) => Some((Err(axum::Error::new(error)), (inner, None, true))),
                        };
                    }
                }
            }
        },
    ))
}

#[cfg(test)]
mod tests;

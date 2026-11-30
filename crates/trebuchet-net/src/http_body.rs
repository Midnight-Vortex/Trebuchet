//! Reading answer bodies with a size limit: a server cannot make the client read more than it needs (an answer without
//! `Content-Length` is read in chunks and abandoned at the limit).

/// Most bytes read of an answer that is only looked at for a short text (an error message, an IP address).
pub(crate) const MAX_SHORT_BODY: usize = 16 * 1024;

/// The body as text (invalid UTF-8 replaced), `None` when it is longer than `limit` bytes (the rest is not read) or
/// could not be read.
pub(crate) async fn read_text_limited(mut response: reqwest::Response, limit: usize) -> Option<String> {
    if response.content_length().is_some_and(|length| length > limit as u64) {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > limit {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_http::{Reply, client, serve};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn short_bodies_are_read_and_long_ones_refused() {
        let (address, _) = serve(|request, _| match request.target.as_str() {
            "/short" => Reply::status(200, "Grüße"),
            _ => Reply::status(200, &"x".repeat(MAX_SHORT_BODY + 1)),
        })
        .await;
        let http = client();
        let short = http.get(format!("http://{address}/short")).send().await.unwrap();
        assert_eq!(read_text_limited(short, MAX_SHORT_BODY).await.as_deref(), Some("Grüße"));
        let long = http.get(format!("http://{address}/long")).send().await.unwrap();
        assert_eq!(read_text_limited(long, MAX_SHORT_BODY).await, None, "Refused by its Content-Length");
    }

    #[tokio::test]
    async fn an_endless_body_without_length_is_abandoned_at_the_limit() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut head = [0u8; 1024];
            let _ = stream.read(&mut head).await;
            // No Content-Length: the body ends when the connection closes, which this server never does by itself.
            stream.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n").await.unwrap();
            let chunk = vec![b'x'; 64 * 1024];
            while stream.write_all(&chunk).await.is_ok() {}
        });
        let response = client().get(format!("http://{address}/")).send().await.unwrap();
        assert!(response.content_length().is_none());
        let read = tokio::time::timeout(Duration::from_secs(10), read_text_limited(response, MAX_SHORT_BODY)).await;
        assert_eq!(read, Ok(None));
    }
}

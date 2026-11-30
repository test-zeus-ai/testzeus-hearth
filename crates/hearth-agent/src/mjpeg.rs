//! MJPEG in and out.
//!
//! WebDriverAgent's MJPEG server writes a boundary that does not match the one it announces, so
//! the parser ignores boundaries entirely: it finds each part's `Content-Length` header, skips to
//! the blank line and takes exactly that many bytes. ffmpeg's `mpjpeg` output has the same shape.

use anyhow::{Result, bail};
use bytes::{Buf, Bytes, BytesMut};
use futures::StreamExt;

use crate::device::Frames;

/// Boundary of the live view the agent serves.
pub const BOUNDARY: &str = "hearthframe";
/// Larger headers mean the input is not MJPEG.
const MAX_HEADER: usize = 16 * 1024;
/// Larger frames are refused.
const MAX_FRAME: usize = 32 * 1024 * 1024;

/// Incremental multipart parser keyed on `Content-Length`.
#[derive(Default)]
pub struct PartParser {
    buf: BytesMut,
    /// Length of the body being read, once its headers are parsed.
    want: Option<usize>,
}

impl PartParser {
    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    /// The next complete part body, `Ok(None)` when more input is needed.
    pub fn next_part(&mut self) -> Result<Option<Bytes>> {
        loop {
            if let Some(n) = self.want {
                if self.buf.len() < n {
                    return Ok(None);
                }
                self.want = None;
                return Ok(Some(self.buf.split_to(n).freeze()));
            }
            let Some(end) = find(&self.buf, b"\r\n\r\n") else {
                if self.buf.len() > MAX_HEADER {
                    // Keep the tail in case a header block starts there.
                    let drop = self.buf.len() - MAX_HEADER / 2;
                    self.buf.advance(drop);
                }
                return Ok(None);
            };
            let head = String::from_utf8_lossy(&self.buf[..end]).into_owned();
            self.buf.advance(end + 4);
            if let Some(n) = content_length(&head) {
                if n > MAX_FRAME {
                    bail!("MJPEG frame of {n} bytes is too large");
                }
                self.want = Some(n);
            }
            // A header block without Content-Length (e.g. the stream preamble) is skipped.
        }
    }
}

fn content_length(head: &str) -> Option<usize> {
    head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse().ok())
            .flatten()
    })
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Turns a byte stream of multipart MJPEG into JPEG frames.
pub fn parse_stream<S, E>(input: S) -> Frames
where
    S: futures::Stream<Item = std::result::Result<Bytes, E>> + Send + 'static,
    E: std::fmt::Display + Send + 'static,
{
    let state = (Box::pin(input), PartParser::default(), false);
    futures::stream::unfold(state, |(mut input, mut parser, done)| async move {
        if done {
            return None;
        }
        loop {
            match parser.next_part() {
                Ok(Some(frame)) => return Some((Ok(frame), (input, parser, false))),
                Ok(None) => {}
                Err(e) => return Some((Err(e), (input, parser, true))),
            }
            match input.next().await {
                Some(Ok(chunk)) => parser.push(&chunk),
                Some(Err(e)) => {
                    let err = anyhow::anyhow!("MJPEG source failed: {e}");
                    return Some((Err(err), (input, parser, true)));
                }
                None => return None,
            }
        }
    })
    .boxed()
}

/// One part of the agent's own `multipart/x-mixed-replace` output.
pub fn encode_part(jpeg: &[u8]) -> Bytes {
    let mut out = BytesMut::with_capacity(jpeg.len() + 96);
    out.extend_from_slice(
        format!(
            "--{BOUNDARY}\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
            jpeg.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(jpeg);
    out.extend_from_slice(b"\r\n");
    out.freeze()
}

pub fn content_type() -> String {
    format!("multipart/x-mixed-replace; boundary={BOUNDARY}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(boundary: &str, body: &[u8]) -> Vec<u8> {
        let mut v = format!(
            "{boundary}\r\nContent-type: image/jpg\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        v.extend_from_slice(body);
        v.extend_from_slice(b"\r\n");
        v
    }

    #[test]
    fn parses_parts_with_a_broken_boundary() {
        let mut p = PartParser::default();
        // WDA announces one boundary and writes another; bodies may contain CRLFs.
        let mut input = b"HTTP-ish preamble\r\n\r\n".to_vec();
        input.extend(part("--BoundaryString", b"\xff\xd8one\r\n\r\nx\xff\xd9"));
        input.extend(part("BoundaryString", b"\xff\xd8two\xff\xd9"));
        p.push(&input);
        let a = p.next_part().expect("ok").expect("frame");
        assert_eq!(&a[..], b"\xff\xd8one\r\n\r\nx\xff\xd9");
        let b = p.next_part().expect("ok").expect("frame");
        assert_eq!(&b[..], b"\xff\xd8two\xff\xd9");
        assert!(p.next_part().expect("ok").is_none());
    }

    #[test]
    fn handles_input_split_anywhere() {
        let body = b"\xff\xd8abcdefgh\xff\xd9";
        let input = [part("--ffmpeg", body), part("--ffmpeg", body)].concat();
        for split in 1..input.len() {
            let mut p = PartParser::default();
            let mut frames = Vec::new();
            for chunk in input.chunks(split) {
                p.push(chunk);
                while let Some(f) = p.next_part().expect("ok") {
                    frames.push(f);
                }
            }
            assert_eq!(frames.len(), 2, "split {split}");
            assert!(frames.iter().all(|f| &f[..] == body));
        }
    }

    #[test]
    fn header_name_is_case_insensitive() {
        assert_eq!(content_length("CONTENT-LENGTH: 12"), Some(12));
        assert_eq!(content_length("content-length:7\r\nx: y"), Some(7));
        assert_eq!(content_length("Content-Type: image/jpeg"), None);
    }

    #[test]
    fn refuses_huge_frames() {
        let mut p = PartParser::default();
        p.push(b"--b\r\nContent-Length: 999999999\r\n\r\n");
        assert!(p.next_part().is_err());
    }

    #[test]
    fn garbage_does_not_grow_without_bound() {
        let mut p = PartParser::default();
        for _ in 0..100 {
            p.push(&[b'x'; 1024]);
            assert!(p.next_part().expect("ok").is_none());
        }
        assert!(p.buf.len() <= MAX_HEADER + 1024);
    }

    #[test]
    fn encoded_parts_parse_back() {
        let mut p = PartParser::default();
        p.push(&encode_part(b"jpeg1"));
        p.push(&encode_part(b"jpeg2"));
        assert_eq!(&p.next_part().expect("ok").expect("f")[..], b"jpeg1");
        assert_eq!(&p.next_part().expect("ok").expect("f")[..], b"jpeg2");
    }

    #[tokio::test]
    async fn stream_yields_frames() {
        let chunks: Vec<std::result::Result<Bytes, String>> = vec![
            Ok(Bytes::from(encode_part(b"a")[..10].to_vec())),
            Ok(Bytes::from(encode_part(b"a")[10..].to_vec())),
            Ok(encode_part(b"b")),
        ];
        let frames: Vec<_> = parse_stream(futures::stream::iter(chunks)).collect().await;
        assert_eq!(frames.len(), 2);
        assert_eq!(&frames[1].as_ref().expect("ok")[..], b"b");
    }
}

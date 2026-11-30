//! Shaping tool results: truncated text, JSON, images and tool errors.

use std::fmt::Display;

use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::Value;

use crate::client::FarmResult;

/// The most text one tool answer carries, in bytes.
pub const MAX_TEXT: usize = 20 * 1024;

/// Cuts `text` to at most `max` bytes on a character boundary and says so when it does.
pub fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n[truncated: showing the first {end} of {} bytes]",
        &text[..end],
        text.len()
    )
}

/// Text content, truncated to [`MAX_TEXT`].
pub fn text(s: impl AsRef<str>) -> ContentBlock {
    ContentBlock::text(truncate(s.as_ref(), MAX_TEXT))
}

/// Pretty JSON as text content, truncated to [`MAX_TEXT`].
pub fn json(v: &Value) -> ContentBlock {
    text(serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string()))
}

/// Image content from base64 data.
pub fn image(base64: String, mime: &str) -> ContentBlock {
    ContentBlock::image(base64, mime)
}

/// A tool error the agent reads.
pub fn failure(e: impl Display) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(e.to_string())])
}

/// Turns the outcome of a tool into its result: content on success, a tool error otherwise.
pub fn finish(outcome: FarmResult<Vec<ContentBlock>>) -> CallToolResult {
    match outcome {
        Ok(content) => CallToolResult::success(content),
        Err(e) => failure(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_is_kept() {
        assert_eq!(truncate("hello", 10), "hello");
    }

    #[test]
    fn long_text_is_cut_and_says_so() {
        let out = truncate(&"a".repeat(30), 10);
        assert!(out.starts_with("aaaaaaaaaa\n[truncated"));
        assert!(out.contains("first 10 of 30 bytes"));
    }

    #[test]
    fn cuts_on_a_char_boundary() {
        let out = truncate("ééééé", 3);
        assert!(out.starts_with("é\n"));
    }

    #[test]
    fn json_is_pretty_and_capped() {
        let v = serde_json::json!({"a": "x".repeat(MAX_TEXT * 2)});
        let block = json(&v);
        let t = block.as_text().expect("text").text.clone();
        assert!(t.len() < MAX_TEXT + 200);
        assert!(t.contains("[truncated"));
    }

    #[test]
    fn failures_are_tool_errors() {
        let r = failure("nope");
        assert_eq!(r.is_error, Some(true));
    }
}

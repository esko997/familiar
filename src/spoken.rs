//! Voice streaming and spoken-text helpers.
//! The dialog WebSocket streams completed sentences to TTS as the model
//! generates them, while the HTTP spoken route takes the opening sentence.
use crate::server::{Failure, Result};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use tokio::sync::mpsc;

const LIMIT: usize = 450;
pub type Opening = mpsc::UnboundedSender<String>;

/// Strip lightweight markdown for spoken delivery without artificially
/// truncating thoughtful replies.
pub fn clean(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let body = trimmed.trim_start_matches('#').trim();
        let body = body
            .strip_prefix("- ")
            .or_else(|| body.strip_prefix("* "))
            .unwrap_or(body);
        if !out.is_empty() {
            out.push(' ');
        }
        for ch in body.chars() {
            if !matches!(ch, '*' | '`') {
                out.push(ch);
            }
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Bounded passage helper retained for legacy single-packet `/v1/audio/spoken`.
pub fn passage(raw: &str) -> String {
    let mut text = clean(raw);
    if text.len() > LIMIT {
        let prefix = &text[..text.floor_char_boundary(LIMIT)];
        let end = prefix
            .rfind('.')
            .filter(|&i| i >= 100)
            .map(|i| i + 1)
            .or_else(|| prefix.rfind(' ').filter(|&i| i > 0))
            .unwrap_or(prefix.len());
        text.truncate(end);
    }
    text
}

// Look for a complete sentence, including a following delimiter. Skip
// decimals, dotted initials and short abbreviations like "Dr.".
fn boundary(text: &str) -> Option<usize> {
    text.as_bytes().windows(2).enumerate().find_map(|(i, w)| {
        if !(38..=215).contains(&i)
            || !matches!(w[0], b'.' | b'!' | b'?')
            || !w[1].is_ascii_whitespace()
        {
            return None;
        }
        if w[0] == b'.' {
            let word = text[..i].split_whitespace().next_back()?;
            if word.len() <= 1
                || word.contains('.')
                || matches!(
                    word,
                    "Dr" | "Ms" | "Mr" | "Mrs" | "Prof" | "St" | "Jr" | "Sr" | "vs" | "e.g" | "i.e"
                )
            {
                return None;
            }
        }
        Some(i + 1)
    })
}

// Long replies have no model generation boundary. Limit each TTS call
// even for code, links or languages without whitespace.
pub fn segment(text: &str) -> usize {
    let end = text.floor_char_boundary(220);
    let prefix = &text[..end];
    boundary(prefix).unwrap_or_else(|| {
        if end == text.len() {
            end
        } else {
            prefix
                .rfind(char::is_whitespace)
                .filter(|i| *i >= 60)
                .unwrap_or(end)
        }
    })
}

pub fn split(text: &str) -> usize {
    // Match the first streamed boundary exactly so the opening is
    // synthesized only once, independent of the final answer length.
    boundary(text).unwrap_or(text.len())
}

#[derive(Default)]
struct ToolAcc {
    id: String,
    kind: String,
    name: String,
    arguments: String,
}

#[derive(Default)]
struct Decoder {
    pending: Vec<u8>,
    total: usize,
    model: Option<String>,
    content: String,
    emitted_raw: usize,
    streamed_any: bool,
    tools: BTreeMap<usize, ToolAcc>,
    finish_reason: Option<String>,
    done: bool,
}

impl Decoder {
    fn flush_sentences(&mut self, tx: Option<&Opening>, final_flush: bool) {
        let Some(tx) = tx else { return };
        if !self.tools.is_empty() {
            return;
        }
        while self.emitted_raw < self.content.len() {
            let rest = &self.content[self.emitted_raw..];
            let cut = if let Some(c) = boundary(rest) {
                Some(c)
            } else if rest.len() >= 220 {
                Some(segment(rest))
            } else if final_flush {
                Some(rest.len())
            } else {
                None
            };
            let Some(cut) = cut else { break };
            let piece = clean(&rest[..cut]);
            if !piece.is_empty() && tx.send(piece).is_ok() {
                self.streamed_any = true;
            }
            let tail = &rest[cut..];
            let ws = tail.len() - tail.trim_start().len();
            self.emitted_raw += cut + ws;
        }
    }

    fn push(&mut self, chunk: &[u8], tx: Option<&Opening>, allow_tools: bool) -> Result<()> {
        self.total += chunk.len();
        if self.total > 2 * 1024 * 1024 {
            return Err(Failure::Upstream);
        }
        for part in chunk.split_inclusive(|&b| b == b'\n') {
            self.pending.extend_from_slice(part);
            if !part.ends_with(b"\n") {
                continue;
            }
            let bytes = self.pending.trim_ascii();
            if let Some(data) = bytes.strip_prefix(b"data:") {
                let data = data.trim_ascii();
                if self.done {
                    return Err(Failure::Upstream);
                }
                if data == b"[DONE]" {
                    self.done = true;
                } else {
                    let event: Value =
                        serde_json::from_slice(data).map_err(|_| Failure::Upstream)?;
                    if event.get("error").is_some() {
                        return Err(Failure::Upstream);
                    }
                    if self.model.is_none()
                        && let Some(m) = event["model"].as_str()
                    {
                        self.model = Some(m.to_owned());
                    }
                    let choice = &event["choices"][0];
                    let delta = &choice["delta"];
                    if allow_tools
                        && let Some(calls) = delta["tool_calls"].as_array()
                    {
                        for call in calls {
                            let idx = call["index"].as_u64().unwrap_or(0) as usize;
                            let entry = self.tools.entry(idx).or_default();
                            if let Some(id) = call["id"].as_str() {
                                entry.id.push_str(id);
                            }
                            if let Some(kind) = call["type"].as_str() {
                                entry.kind = kind.to_owned();
                            }
                            if let Some(name) = call["function"]["name"].as_str() {
                                entry.name.push_str(name);
                            }
                            if let Some(args) = call["function"]["arguments"].as_str() {
                                entry.arguments.push_str(args);
                            }
                        }
                    }
                    if let Some(text) = delta["content"].as_str().filter(|s| !s.is_empty()) {
                        if self.finish_reason.is_some() {
                            return Err(Failure::Upstream);
                        }
                        self.content.push_str(text);
                        if self.content.len() > 65536 || self.content.contains("<think>") {
                            return Err(Failure::Upstream);
                        }
                        self.flush_sentences(tx, false);
                    }
                    if let Some(reason) = choice["finish_reason"].as_str() {
                        if !matches!(reason, "stop" | "length" | "tool_calls") {
                            return Err(Failure::Upstream);
                        }
                        self.finish_reason = Some(reason.to_owned());
                    }
                }
            }
            self.pending.clear();
        }
        Ok(())
    }

    fn finish_text(mut self, tx: Option<&Opening>) -> Result<String> {
        let Some(reason) = self.finish_reason.as_deref() else {
            return Err(Failure::Upstream);
        };
        if !matches!(reason, "stop" | "length")
            || !self.done
            || self.content.trim().is_empty()
            || !self.pending.trim_ascii().is_empty()
        {
            return Err(Failure::Upstream);
        }
        self.flush_sentences(tx, true);
        Ok(self.content.trim().to_owned())
    }

    fn finish_completion(mut self, tx: Option<&Opening>) -> Result<Streamed> {
        let Some(reason) = self.finish_reason.clone() else {
            return Err(Failure::Upstream);
        };
        if !self.done || !self.pending.trim_ascii().is_empty() {
            return Err(Failure::Upstream);
        }
        let has_tools = !self.tools.is_empty();
        if !has_tools && matches!(reason.as_str(), "stop" | "length") {
            self.flush_sentences(tx, true);
        }
        let mut message = json!({
            "role": "assistant",
            "content": if self.content.is_empty() { Value::Null } else { json!(self.content) }
        });
        if has_tools {
            let calls: Vec<Value> = self
                .tools
                .into_values()
                .map(|t| {
                    json!({
                        "id": t.id,
                        "type": if t.kind.is_empty() { "function" } else { &t.kind },
                        "function": {
                            "name": t.name,
                            "arguments": t.arguments
                        }
                    })
                })
                .collect();
            message["tool_calls"] = json!(calls);
        }
        let mut value = json!({
            "choices": [{
                "finish_reason": reason,
                "message": message
            }]
        });
        if let Some(model) = self.model {
            value["model"] = json!(model);
        }
        Ok(Streamed {
            value,
            streamed_speech: self.streamed_any,
        })
    }
}

pub struct Streamed {
    pub value: Value,
    #[cfg_attr(not(test), allow(dead_code))]
    pub streamed_speech: bool,
}

pub async fn read(mut response: reqwest::Response, tx: Opening) -> Result<String> {
    let mut decoder = Decoder::default();
    while let Some(chunk) = response.chunk().await? {
        decoder.push(&chunk, Some(&tx), false)?;
    }
    decoder.finish_text(Some(&tx))
}

/// Read either an SSE stream or a standard JSON completion response.
/// When streaming plain text (no tool calls), emits finished sentences to `tx`
/// live while the model continues generating.
pub async fn read_completion(
    mut response: reqwest::Response,
    max_json: usize,
    tx: Option<&Opening>,
) -> Result<Streamed> {
    let sse = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|s| s.to_str().ok())
        .is_some_and(|s| s.starts_with("text/event-stream"));
    if sse {
        let mut decoder = Decoder::default();
        while let Some(chunk) = response.chunk().await? {
            decoder.push(&chunk, tx, true)?;
        }
        return decoder.finish_completion(tx);
    }
    let raw = crate::upstream::bounded(Ok(response), max_json).await?;
    let value: Value = serde_json::from_slice(&raw).map_err(|_| Failure::Upstream)?;
    Ok(Streamed {
        value,
        streamed_speech: false,
    })
}

// Length-delimited JSON followed by one aligned WAV, so the device can
// play directly from PSRAM. A zero-length WAV leaves a text-only answer.
pub fn packet(answer: &crate::Turn, text: &str, cut: usize, wav: &[u8]) -> Vec<u8> {
    let mut meta =
        json!({"conversation_id":answer.conversation_id, "text":text, "opening_bytes":cut});
    if let Some(id) = &answer.action_id {
        meta["action_id"] = json!(id);
        meta["action_preview"] = json!(answer.action_preview);
        meta["editable"] = json!(answer.editable);
    }
    if let Some(id) = &answer.image_id {
        meta["image_id"] = json!(id);
    }
    let mut header = meta.to_string().into_bytes();
    header.resize(header.len().next_multiple_of(4), b' ');
    let mut out = Vec::with_capacity(4 + header.len() + wav.len());
    out.extend_from_slice(&(header.len() as u32).to_le_bytes());
    out.extend(header);
    out.extend(wav);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incremental_utf8_and_private_deltas() {
        let first = "Le café is French for coffee and is also a place to meet people.";
        let second = "It is especially popular in the morning when folks stop by for espresso.";
        let msg = json!({"choices":[{"delta":{"reasoning_content":"SECRET", "content":format!("{first} {second}")}}]});
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut d = Decoder::default();
        for byte in format!(":ping\r\ndata: {msg}\r\n\r\n").bytes() {
            d.push(&[byte], Some(&tx), false).unwrap();
        }
        assert_eq!(rx.try_recv().unwrap(), first);
        d.push(
            b"data: {\"choices\":[{\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
            Some(&tx),
            false,
        )
        .unwrap();
        assert_eq!(d.finish_text(Some(&tx)).unwrap(), format!("{first} {second}"));
        assert_eq!(rx.try_recv().unwrap(), second);
    }

    #[test]
    fn tool_call_sse_reassembles_without_emitting_speech() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut d = Decoder::default();
        for chunk in [
            "data: {\"model\":\"qwen4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"fleet_overview\",\"arguments\":\"{\\\"scope\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"active\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n",
        ] {
            d.push(chunk.as_bytes(), Some(&tx), true).unwrap();
        }
        let streamed = d.finish_completion(Some(&tx)).unwrap();
        assert!(!streamed.streamed_speech);
        assert!(rx.try_recv().is_err());
        assert_eq!(streamed.value["model"], "qwen4");
        assert_eq!(
            streamed.value["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
            "fleet_overview"
        );
        assert_eq!(
            streamed.value["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
            "{\"scope\":\"active\"}"
        );
    }

    #[test]
    fn partial_answers_are_rejected() {
        for bytes in [
            "data: broken\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"half\"}}]}\n",
            "data: [DONE]\n",
            "data: {\"error\":{}}\n",
        ] {
            let mut d = Decoder::default();
            assert!(
                d.push(bytes.as_bytes(), None, false)
                    .and_then(|_| d.finish_text(None))
                    .is_err()
            );
        }
        assert!(
            Decoder::default()
                .push(&vec![0; 2 * 1024 * 1024 + 1], None, false)
                .is_err()
        );
    }

    #[test]
    fn clean_strips_markdown_without_truncating() {
        let long = format!("## Summary\n- **First** point with `code`. {}", "word ".repeat(150));
        let cleaned = clean(&long);
        assert!(cleaned.len() > 600);
        assert!(!cleaned.contains('*') && !cleaned.contains('`') && !cleaned.contains('#'));
        assert!(cleaned.starts_with("Summary First point with code."));
    }

    #[test]
    fn streaming_markdown_and_utf8_never_misaligns_or_drops_text() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut d = Decoder::default();
        let deltas = [
            "Here’s what I found:\n\n",
            "- **AYN Thor** — your primary daily driver with Cocoon and RetroArch. ",
            "\n- **Pocket DMG** — mirrored setup with roaming saves across both devices. ",
            "\n- **Miyoo** — stowed away until you pull it back out for travel.",
        ];
        for piece in deltas {
            let ev = json!({"choices":[{"delta":{"content":piece}}]});
            d.push(format!("data: {ev}\n\n").as_bytes(), Some(&tx), true)
                .unwrap();
        }
        d.push(
            b"data: {\"choices\":[{\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
            Some(&tx),
            true,
        )
        .unwrap();
        let _ = d.finish_completion(Some(&tx)).unwrap();
        drop(tx);
        let mut parts = Vec::new();
        while let Ok(s) = rx.try_recv() {
            parts.push(s);
        }
        let joined = parts.join(" ");
        assert!(joined.contains("AYN Thor — your primary"));
        assert!(joined.contains("Pocket DMG — mirrored"));
        assert!(joined.contains("Miyoo — stowed away until you pull it back out for travel."));
    }

    #[test]
    fn passage_bounds() {
        assert_eq!(passage(&"界".repeat(300)).len(), 450);
        let text = format!(
            "{} Dr. Moon mentioned the U.S. yesterday. {}",
            "a".repeat(57),
            "b".repeat(48)
        );
        assert!(text[..split(&text)].ends_with("yesterday."));
        assert_eq!(split("Yes."), 4);
        let simple =
            "The giraffe is the tallest animal on land. It can grow over five meters tall.";
        assert_eq!(
            &simple[..split(simple)],
            "The giraffe is the tallest animal on land."
        );
        let number = "An average walking speed is roughly 3.14 miles an hour. It varies.";
        assert!(number[..split(number)].ends_with("hour."));
    }
}

#[test]
fn long_unicode_segments_are_bounded_and_complete() {
    let message = format!("{}{}", "🐾".repeat(501), "a".repeat(900));
    let mut rest = message.as_str();
    let mut result = String::new();
    while !rest.is_empty() {
        let end = segment(rest);
        assert!((1..=220).contains(&end));
        result.push_str(&rest[..end]);
        rest = &rest[end..];
    }
    assert_eq!(result, message);
}

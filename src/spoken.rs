//! Both opt-in voice routes synthesize an opening sentence during generation.
//! The spoken HTTP route waits for a committed answer. The dialog socket can
//! send an opening early and separately reports the completed exchange.
use crate::server::{Failure, Result};
use serde_json::{Value, json};
use tokio::sync::oneshot;

const LIMIT: usize = 450;
pub type Opening = oneshot::Sender<String>;

pub fn passage(raw: &str) -> String {
    let mut text = raw.trim().replace(['*', '`'], "");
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
struct Decoder {
    pending: Vec<u8>,
    total: usize,
    content: String,
    finished: bool,
    done: bool,
}

impl Decoder {
    fn push(&mut self, chunk: &[u8], opening: &mut Option<Opening>) -> Result<()> {
        self.total += chunk.len();
        if self.total > 1024 * 1024 {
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
                    let choice = &event["choices"][0];
                    if let Some(delta) = choice["delta"]["content"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                    {
                        if self.finished {
                            return Err(Failure::Upstream);
                        }
                        self.content.push_str(delta);
                        if self.content.len() > 32768 || self.content.contains("<think>") {
                            return Err(Failure::Upstream);
                        }
                        if opening.is_some() && self.content.len() <= 512 {
                            let so_far = self.content.trim_start().replace(['*', '`'], "");
                            if let Some(i) = boundary(&so_far)
                                && let Some(tx) = opening.take()
                            {
                                let _ = tx.send(so_far[..i].into());
                            }
                        }
                    }
                    if let Some(reason) = choice["finish_reason"].as_str() {
                        if !matches!(reason, "stop" | "length") {
                            return Err(Failure::Upstream);
                        }
                        self.finished = true;
                    }
                }
            }
            self.pending.clear();
        }
        Ok(())
    }
    fn finish(self) -> Result<String> {
        if !self.finished
            || !self.done
            || self.content.trim().is_empty()
            || !self.pending.trim_ascii().is_empty()
        {
            return Err(Failure::Upstream);
        }
        Ok(self.content.trim().to_owned())
    }
}

pub async fn read(mut response: reqwest::Response, tx: Opening) -> Result<String> {
    let mut decoder = Decoder::default();
    let mut opening = Some(tx);
    while let Some(chunk) = response.chunk().await? {
        decoder.push(&chunk, &mut opening)?;
    }
    decoder.finish()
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
        let msg = json!({"choices":[{"delta":{"reasoning_content":"SECRET", "content":format!("{first} More.")}}]});
        let (tx, mut rx) = oneshot::channel();
        let mut tx = Some(tx);
        let mut d = Decoder::default();
        for byte in format!(":ping\r\ndata: {msg}\r\n\r\n").bytes() {
            d.push(&[byte], &mut tx).unwrap();
        }
        assert_eq!(rx.try_recv().unwrap(), first);
        d.push(
            b"data: {\"choices\":[{\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
            &mut tx,
        )
        .unwrap();
        assert_eq!(d.finish().unwrap(), format!("{first} More."));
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
                d.push(bytes.as_bytes(), &mut None)
                    .and_then(|_| d.finish())
                    .is_err()
            );
        }
        assert!(
            Decoder::default()
                .push(&vec![0; 1024 * 1024 + 1], &mut None)
                .is_err()
        );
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

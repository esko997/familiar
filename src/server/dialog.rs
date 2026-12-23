//! One authenticated socket per hold. Only a command following the final
//! transcript starts a turn. Dropping the socket cancels outstanding work.
use super::{App, Failure, Identity, Result, dashboard::Event, turn_with_cues};
use crate::{Ask, spoken};
use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt, stream::SplitSink};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
const ACK_DELAY: Duration = Duration::from_millis(1100);
const CUE_DEBOUNCE: Duration = Duration::from_millis(220);

pub(super) type CueSender = tokio::sync::mpsc::UnboundedSender<&'static str>;

pub(super) fn cue_phrase(key: &str) -> &'static str {
    match key {
        "web" => "Checking the web.",
        "notes" => "Checking your notes.",
        "calendar" => "Checking your calendar.",
        "agents" => "Checking your agents.",
        "handbook" => "Checking the handbook.",
        "memory" => "Checking my memory.",
        "thinking" => "Let me think that through.",
        _ => "One moment.",
    }
}

// Small, fixed set of cached neutral cue clips per installed voice. Never
// retain user utterances; keys are drawn only from the static allowlist above.
#[derive(Default)]
pub(super) struct Acknowledgements(Mutex<HashMap<(String, &'static str), Arc<[u8]>>>);

impl Acknowledgements {
    async fn clip(&self, app: &App, voice: &str, cue_key: &str) -> Option<(&'static str, Arc<[u8]>)> {
        let phrase = cue_phrase(cue_key);
        let cache_key = (voice.to_owned(), phrase);
        if let Some(wav) = self.0.lock().unwrap().get(&cache_key).cloned() {
            return Some((phrase, wav));
        }
        let wav = app.upstream.synthesize(phrase, Some(voice)).await.ok()?;
        let (rate, bytes) = pcm(&wav)?;
        if bytes.len() > rate as usize * 5 || wav.len() > 256 * 1024 {
            return None;
        }
        let wav: Arc<[u8]> = wav.into();
        let mut map = self.0.lock().unwrap();
        if map.len() < 128 {
            map.insert(cache_key, wav.clone());
        }
        Some((phrase, wav))
    }
}
use tokio::time::timeout;

type Sender = SplitSink<WebSocket, Message>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Speak {
    voice: String,
    conversation_id: Option<String>,
    request_id: Option<String>,
    revise_id: Option<String>,
    #[serde(default)]
    streaming: bool,
}

pub(super) async fn run(
    socket: WebSocket,
    app: &App,
    client: Identity,
    text: String,
    event: &mut Event,
) {
    let (mut out, mut input) = socket.split();
    let Ok(Some(Ok(Message::Text(cmd)))) = timeout(Duration::from_secs(5), input.next()).await
    else {
        return;
    };
    let Ok(cmd) = serde_json::from_str::<Speak>(&cmd) else {
        return;
    };
    // There is no command stream after Speak. Close, transport failure or
    // additional application data all cancel this turn. Pings are handled
    // automatically by tungstenite.
    let disconnected =
        async { while let Some(Ok(Message::Ping(_) | Message::Pong(_))) = input.next().await {} };
    let result = tokio::select! {
        biased;
        _ = disconnected => return,
        value = timeout(Duration::from_secs(if cmd.streaming {1800} else {90}), reply(app,&client, &mut out, cmd, text, event)) => value,
    };
    event.outcome = match &result {
        Ok(Ok(())) if event.degraded => "degraded",
        Ok(Ok(())) => "ok",
        Ok(Err(Failure::Busy)) => "busy",
        Err(_) | Ok(Err(Failure::Timeout)) => "timeout",
        _ => "failed",
    };
    if !matches!(result, Ok(Ok(()))) {
        let _ = send(&mut out, Message::Text("E".into())).await;
    }
}

async fn send(out: &mut Sender, msg: Message) -> Result<()> {
    timeout(Duration::from_secs(18), out.send(msg))
        .await
        .map_err(|_| Failure::Timeout)?
        .map_err(|_| Failure::Unavailable)
}

// Strip RIFF metadata before sending bounded mono PCM frames. Some Kokoro
// builds return a LIST chunk and leave the data length open-ended.
fn pcm(wav: &[u8]) -> Option<(u32, &[u8])> {
    if !crate::upstream::wav(wav) {
        return None;
    }
    let mut rate = None;
    let mut data = &wav[12..];
    while data.len() >= 8 {
        let tag = &data[..4];
        let n = u32::from_le_bytes(data[4..8].try_into().ok()?);
        data = &data[8..];
        if tag == b"data" {
            let samples = if n == u32::MAX {
                data
            } else {
                data.get(..n as usize)?
            };
            if samples.is_empty() || !samples.len().is_multiple_of(2) {
                return None;
            }
            return Some((rate?, samples));
        }
        let len = n as usize;
        let chunk = data.get(..len)?;
        if tag == b"fmt " {
            if chunk.get(..4)? != [1, 0, 1, 0] || chunk.get(12..16)? != [2, 0, 16, 0] {
                return None;
            }
            let hz = u32::from_le_bytes(chunk[4..8].try_into().ok()?);
            if !(8000..=48000).contains(&hz) {
                return None;
            }
            rate = Some(hz);
        }
        data = data.get(len + (len % 2)..)?;
    }
    None
}

struct Playback<'a> {
    event: &'a mut Event,
    app: &'a App,
    voice: &'a str,
    out: &'a mut Sender,
    remaining: usize,
}

impl Playback<'_> {
    // Provider errors degrade to captions. A broken socket aborts the turn.
    async fn line(&mut self, text: &str) -> Result<bool> {
        let start = std::time::Instant::now();
        let result = self.app.upstream.synthesize(text, Some(self.voice)).await;
        self.event.synthesis_ms =
            Some(self.event.synthesis_ms.unwrap_or(0) + start.elapsed().as_millis() as u64);
        let Ok(wav) = result else {
            return Ok(false);
        };
        self.play(text, &wav, false).await
    }
    async fn play(&mut self, text: &str, wav: &[u8], ack: bool) -> Result<bool> {
        let Some((rate, samples)) = pcm(wav) else {
            return Ok(false);
        };
        if samples.len() > self.remaining {
            return Ok(false);
        }
        self.remaining -= samples.len();
        let meta = json!({"text":text,"rate":rate,"bytes":samples.len()});
        send(self.out, Message::Text(format!("L{meta}").into())).await?;
        for chunk in samples.chunks(8192) {
            send(self.out, Message::Binary(chunk.to_vec().into())).await?;
            let elapsed = self.event.elapsed();
            self.event.first_audio_ms.get_or_insert(elapsed);
            if ack {
                self.event.ack_ms.get_or_insert(elapsed);
            } else {
                self.event.answer_audio_ms.get_or_insert(elapsed);
            }
        }
        Ok(true)
    }
}

async fn reply(
    app: &App,
    client: &Identity,
    out: &mut Sender,
    cmd: Speak,
    text: String,
    event: &mut Event,
) -> Result<()> {
    super::check_voice(app, &cmd.voice)?;
    event.voice = Some(cmd.voice.clone());
    let _permit = app.speech.try_acquire().map_err(|_| Failure::Busy)?;
    let ask = Ask {
        text,
        conversation_id: cmd.conversation_id,
        request_id: cmd.request_id,
        revise_id: cmd.revise_id,
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let (cue_tx, mut cue_rx) = tokio::sync::mpsc::unbounded_channel::<&'static str>();
    let (meta_tx, mut meta_rx) = tokio::sync::oneshot::channel::<String>();
    let mut playback = Playback {
        event,
        app,
        voice: &cmd.voice,
        out,
        remaining: if cmd.streaming {
            96 * 1024 * 1024 - 256 * 1024
        } else {
            2 * 1024 * 1024
        },
    };
    let streaming_playback = async {
        // Stream every finished sentence directly to TTS as the model writes it.
        // While waiting for the first sentence on tool-assisted turns, emit a
        // concise, cached tool-aware cue (debounced so instant lookups don't
        // chatter) or fall back to "One moment." after ACK_DELAY.
        let wait_for_first = async {
            let fallback = tokio::time::sleep(ACK_DELAY);
            tokio::pin!(fallback);
            let mut played_cue: Option<&'static str> = None;
            loop {
                tokio::select! {
                    biased;
                    line = rx.recv() => return Ok::<_, Failure>(line),
                    Some(cue_key) = cue_rx.recv(), if app.upstream.config.conversational => {
                        if played_cue == Some(cue_key) {
                            continue;
                        }
                        // Brief debounce: if the real answer arrives almost immediately, skip the cue.
                        let debounce = tokio::time::sleep(CUE_DEBOUNCE);
                        tokio::pin!(debounce);
                        tokio::select! {
                            biased;
                            line = rx.recv() => return Ok(line),
                            _ = &mut debounce => {}
                        }
                        if played_cue.is_none() || cue_key == "thinking" {
                            if let Some((phrase, wav)) = app.acks.clip(app, &cmd.voice, cue_key).await {
                                playback.play(phrase, &wav, true).await?;
                                played_cue = Some(cue_key);
                            }
                        }
                    }
                    _ = &mut fallback, if app.upstream.config.conversational && played_cue.is_none() => {
                        if let Some((phrase, wav)) = app.acks.clip(app, &cmd.voice, "default").await {
                            playback.play(phrase, &wav, true).await?;
                            played_cue = Some("default");
                        }
                    }
                }
            }
        };
        let first = wait_for_first.await?;
        let mut played = Vec::new();
        let mut degraded = false;
        let mut sent_meta = false;
        if let Some(mut next_line) = first {
            loop {
                if !sent_meta
                    && let Ok(meta_frame) = meta_rx.try_recv()
                {
                    send(playback.out, Message::Text(meta_frame.into())).await?;
                    sent_meta = true;
                }
                if !playback.line(&next_line).await? {
                    degraded = true;
                    break;
                }
                played.push(next_line);
                if !sent_meta
                    && let Ok(meta_frame) = meta_rx.try_recv()
                {
                    send(playback.out, Message::Text(meta_frame.into())).await?;
                    sent_meta = true;
                }
                match rx.recv().await {
                    Some(line) => next_line = line,
                    None => break,
                }
            }
        }
        if !sent_meta
            && let Ok(meta_frame) = meta_rx.await
        {
            send(playback.out, Message::Text(meta_frame.into())).await?;
            sent_meta = true;
        }
        Ok::<_, Failure>((played, degraded, sent_meta))
    };
    let producer = async {
        let answer = turn_with_cues(app, client, ask, Some(tx), Some(cue_tx)).await?;
        let long = cmd.streaming;
        let text = if answer.verbatim && !long && answer.text.len() > 900 {
            "This reply needs a streaming device. Please update Familiar or ask for a summary."
                .into()
        } else if answer.verbatim {
            let cap = if long { answer.text.len() } else { 900 };
            answer.text[..answer.text.floor_char_boundary(cap)].to_owned()
        } else {
            spoken::clean(&answer.text)
        };
        let mut meta = json!({"text":text,"conversation_id":answer.conversation_id});
        if let Some(name) = super::assistants::active(app, client, &answer.conversation_id).await? {
            meta["assistant"] = json!(name);
        }
        if let Some(id) = &answer.action_id {
            meta["action_id"] = json!(id);
            meta["editable"] = json!(answer.editable);
            meta["action_preview"] = json!(answer.action_preview);
        }
        if let Some(id) = &answer.image_id {
            meta["image_id"] = json!(id);
        }
        let _ = meta_tx.send(format!("A{meta}"));
        Ok::<_, Failure>((answer, text))
    };
    // Sentences stream aloud while the model is still generating the rest of the reply.
    // Only turn() commits history, and only after successful model completion.
    let ((answer, text), (played, stream_degraded, sent_meta)) =
        tokio::try_join!(producer, streaming_playback)?;
    let long = cmd.streaming;
    if !sent_meta {
        let meta = json!({"text":text,"conversation_id":answer.conversation_id});
        send(playback.out, Message::Text(format!("A{meta}").into())).await?;
    }
    if stream_degraded {
        playback.event.degraded = true;
    }
    let mut rest = if stream_degraded {
        ""
    } else if !played.is_empty() {
        let spoken_so_far = played.join(" ");
        text.strip_prefix(&spoken_so_far)
            .map(str::trim_start)
            .unwrap_or("")
    } else if answer.verbatim && long {
        answer.text.trim()
    } else {
        text.as_str()
    };
    while !rest.is_empty() {
        let cut = if long || rest.len() > 220 {
            spoken::segment(rest)
        } else {
            spoken::split(rest)
        };
        if !playback.line(&rest[..cut]).await? {
            playback.event.degraded = true;
            if long && answer.verbatim {
                return Err(Failure::Upstream);
            }
            break;
        }
        rest = rest[cut..].trim_start();
    }
    send(playback.out, Message::Text("D".into())).await?;
    let _ = send(playback.out, Message::Close(None)).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_formats() {
        let mut wav = crate::live::wave(&[2, 0, 4, 0], 22050);
        assert_eq!(pcm(&wav), Some((22050, &[2, 0, 4, 0][..])));
        for end in 0..wav.len() {
            assert_eq!(pcm(&wav[..end]), None);
        }
        wav[40..44].fill(255);
        wav.splice(36..36, *b"LIST\x01\0\0\0x\0");
        assert_eq!(pcm(&wav).unwrap().1, [2, 0, 4, 0]);
        wav[22] = 2;
        assert!(pcm(&wav).is_none());
        wav[22] = 1;
        wav.pop();
        assert!(pcm(&wav).is_none());
    }

    #[test]
    fn tool_cue_phrases_are_clean_and_bounded() {
        for (key, expected) in [
            ("web", "Checking the web."),
            ("notes", "Checking your notes."),
            ("calendar", "Checking your calendar."),
            ("agents", "Checking your agents."),
            ("handbook", "Checking the handbook."),
            ("memory", "Checking my memory."),
            ("thinking", "Let me think that through."),
            ("unknown", "One moment."),
        ] {
            assert_eq!(cue_phrase(key), expected);
        }
    }
}

//! One authenticated socket per hold. Only a command following the final
//! transcript starts a turn. Dropping the socket cancels outstanding work.
use super::{App, Failure, Identity, Result, dashboard::Event, turn};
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
const ACK: &str = "One moment.";
const ACK_DELAY: Duration = Duration::from_millis(1100);

// One fixed, neutral clip per installed voice. Never retain utterances.
// A validated voice is drawn from the service's small, static allowlist.
#[derive(Default)]
pub(super) struct Acknowledgements(Mutex<HashMap<String, Arc<[u8]>>>);

impl Acknowledgements {
    async fn clip(&self, app: &App, voice: &str) -> Option<Arc<[u8]>> {
        if let Some(wav) = self.0.lock().unwrap().get(voice).cloned() {
            return Some(wav);
        }
        let wav = app.upstream.synthesize(ACK, Some(voice)).await.ok()?;
        let (rate, bytes) = pcm(&wav)?;
        if bytes.len() > rate as usize * 4 || wav.len() > 256 * 1024 {
            return None;
        }
        let wav: Arc<[u8]> = wav.into();
        self.0.lock().unwrap().insert(voice.into(), wav.clone());
        Some(wav)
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
        // Send the full answer metadata A{...} between L segments as soon as
        // turn() completes so the client shows the text bubble immediately while
        // remaining sentences keep streaming aloud.
        let cue = async {
            tokio::time::sleep(ACK_DELAY).await;
            app.acks.clip(app, &cmd.voice).await
        };
        let first = tokio::select! {
            biased;
            line = rx.recv() => line,
            clip = cue, if app.upstream.config.conversational => {
                if let Some(wav) = clip {
                    playback.play(ACK, &wav, true).await?;
                }
                rx.recv().await
            }
        };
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
        let answer = turn(app, client, ask, Some(tx)).await?;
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
}

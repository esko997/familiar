//! Optional local speech workers. A connection represents exactly one hold.
//! Interim captions are never an input to chat, search or storage.
use crate::server::{Failure, Result};
use axum::extract::ws::{Message, WebSocket};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::Mutex,
    time::timeout,
};

const MIN_PCM: usize = 10_666;
const PCM_PER_SECOND: usize = 16_000 * 2;
const HOLD_SECONDS: usize = 60;
const MAX_PCM: usize = PCM_PER_SECOND * HOLD_SECONDS;
// Allow 40 ms microphone frames, plus a bounded number of control frames.
const MAX_FRAMES: usize = HOLD_SECONDS * 25 + 100;
pub const MAX_TRANSCRIPT: usize = 4096;
pub const CAPTURE_TIMEOUT: Duration = Duration::from_secs(HOLD_SECONDS as u64 + 15);

const DEFAULT: &str = "piper_lessac";
const EXTRA: [&str; 4] = ["piper_alba", "piper_ryan", "piper_alan", "piper_joe"];

// Keep one Piper model warm, even if several clients switch companions.
// Only static, installed IDs can select a worker directory.
pub struct Piper {
    pub voices: Vec<&'static str>,
    current: Mutex<Worker>,
}
impl Piper {
    pub async fn new(root: &Path) -> Self {
        let mut voices = vec![DEFAULT];
        for id in EXTRA {
            let dir = root.join(id);
            if dir.join("voice.onnx").is_file()
                && dir.join("tokens.txt").is_file()
                && dir.join("espeak-ng-data").is_dir()
            {
                voices.push(id);
            }
        }
        let worker = Worker::new(root, DEFAULT);
        worker.preload().await;
        Self {
            voices,
            current: Mutex::new(worker),
        }
    }
    pub async fn speak(&self, voice: &str, text: &str) -> Result<Vec<u8>> {
        let &id = self
            .voices
            .iter()
            .find(|&&v| v == voice)
            .ok_or(Failure::BadInput)?;
        let mut worker = self.current.lock().await;
        if worker.mode != id {
            *worker = Worker::new(&worker.directory, id);
        }
        worker.speak(text).await
    }
}

pub struct Worker {
    directory: PathBuf,
    mode: &'static str,
    idle: Mutex<Option<Child>>,
}
impl Worker {
    pub fn new(root: &Path, mode: &'static str) -> Self {
        Self {
            directory: root.to_owned(),
            mode,
            idle: Mutex::new(None),
        }
    }
    fn start(&self) -> Result<Child> {
        // Legacy bundles use the original "piper" command and directory.
        let (directory, mode) = match self.mode {
            DEFAULT => ("piper", "piper"),
            id if EXTRA.contains(&id) => (id, "voice"),
            mode => (mode, mode),
        };
        let cwd = self.directory.join(directory);
        let mut command = if self.mode == "gpu" {
            let mut cmd = Command::new(cwd.join("lib/ld-linux-x86-64.so.2"));
            cmd.arg("--library-path")
                .arg(cwd.join("lib"))
                .arg("./worker")
                .env("VK_ICD_FILENAMES", cwd.join("radeon.json"))
                .env("XDG_RUNTIME_DIR", "/tmp");
            cmd
        } else {
            let mut cmd = Command::new(self.directory.join("helper"));
            cmd.arg(mode);
            cmd
        };
        command
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| Failure::Unavailable)
    }
    // Remove a worker from the pool before IO. A timeout or disconnect
    // destroys it instead of leaking a partial reply into the next turn.
    pub async fn preload(&self) {
        if let Ok(child) = self.start() {
            *self.idle.lock().await = Some(child);
        }
    }
    async fn acquire(&self) -> Result<Child> {
        match self.idle.lock().await.take() {
            Some(c) => Ok(c),
            None => self.start(),
        }
    }
    pub async fn recognize(&self, pcm: &[u8]) -> Result<String> {
        let mut child = self.acquire().await?;
        // Preserve the quick fallback for short recordings. A full minute
        // may require several decoder windows.
        let budget = Duration::from_secs(3 * pcm.len().div_ceil(15 * PCM_PER_SECOND) as u64);
        let data = timeout(budget, packet(&mut child, pcm, MAX_TRANSCRIPT))
            .await
            .map_err(|_| Failure::Timeout)??;
        let text = String::from_utf8(data).map_err(|_| Failure::Upstream)?;
        *self.idle.lock().await = Some(child);
        Ok(text.trim().to_owned())
    }
    async fn speak(&self, text: &str) -> Result<Vec<u8>> {
        let mut child = self.acquire().await?;
        let data = timeout(
            Duration::from_secs(12),
            packet(&mut child, text.as_bytes(), 12_000_000),
        )
        .await
        .map_err(|_| Failure::Timeout)??;
        if data.is_empty() || data.len() % 2 != 0 {
            return Err(Failure::Upstream);
        }
        *self.idle.lock().await = Some(child);
        Ok(wave(&data, 22050))
    }
}
async fn packet(p: &mut Child, input: &[u8], max: usize) -> Result<Vec<u8>> {
    let stdin = p.stdin.as_mut().ok_or(Failure::Unavailable)?;
    let stdout = p.stdout.as_mut().ok_or(Failure::Unavailable)?;
    stdin
        .write_u32_le(input.len() as u32)
        .await
        .map_err(|_| Failure::Upstream)?;
    stdin
        .write_all(input)
        .await
        .map_err(|_| Failure::Upstream)?;
    let n = stdout.read_u32_le().await.map_err(|_| Failure::Upstream)? as usize;
    if n > max {
        return Err(Failure::Upstream);
    }
    let mut out = vec![0; n];
    stdout
        .read_exact(&mut out)
        .await
        .map_err(|_| Failure::Upstream)?;
    Ok(out)
}

pub(crate) fn wave(pcm: &[u8], rate: u32) -> Vec<u8> {
    let mut w = Vec::with_capacity(pcm.len() + 44);
    w.extend(b"RIFF");
    w.extend((pcm.len() as u32 + 36).to_le_bytes());
    w.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    w.extend(rate.to_le_bytes());
    w.extend((rate * 2).to_le_bytes());
    w.extend(b"\x02\0\x10\0data");
    w.extend((pcm.len() as u32).to_le_bytes());
    w.extend(pcm);
    w
}

// Accept only the board's exact WAV layout for the raw PCM decoder.
// General WAV uploads still go through the configured transcription service.
pub fn board_pcm(wav: &[u8]) -> Option<&[u8]> {
    let data = wav.get(44..)?;
    if !(MIN_PCM..=MAX_PCM).contains(&data.len()) || !data.len().is_multiple_of(2) {
        return None;
    }
    let mut expected = wave(&[], 16000);
    let len = data.len() as u32;
    expected[4..8].copy_from_slice(&(36 + len).to_le_bytes());
    expected[40..44].copy_from_slice(&len.to_le_bytes());
    (wav[..44] == expected).then_some(data)
}

pub async fn capture(socket: &mut WebSocket, worker: &Worker) -> Result<Vec<u8>> {
    let mut mic = worker.acquire().await?;
    let mut pcm = Vec::new();
    let mut last = String::new();
    for _ in 0..=MAX_FRAMES {
        match socket.recv().await {
            Some(Ok(Message::Binary(data)))
                if data.len() >= 2
                    && data.len() <= 8192
                    && data.len() % 2 == 0
                    && pcm.len() + data.len() <= MAX_PCM =>
            {
                pcm.extend_from_slice(&data);
                let result = packet(&mut mic, &data, MAX_TRANSCRIPT).await?;
                let partial = String::from_utf8(result)
                    .map_err(|_| Failure::Upstream)?
                    .trim()
                    .to_ascii_lowercase();
                if partial != last && !partial.is_empty() {
                    socket
                        .send(Message::Text(format!("P{partial}").into()))
                        .await
                        .map_err(|_| Failure::Upstream)?;
                    last = partial;
                }
            }
            Some(Ok(Message::Text(s))) if s == "end" && pcm.len() >= MIN_PCM => {
                // Reset the decoder before another connection can use it.
                packet(&mut mic, &[], MAX_TRANSCRIPT).await?;
                *worker.idle.lock().await = Some(mic);
                return Ok(wave(&pcm, 16000));
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => (),
            _ => return Err(Failure::BadInput),
        }
    }
    Err(Failure::BadInput)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn board_layout() {
        let mut wav = wave(&[0; 12000], 16000);
        assert_eq!(board_pcm(&wav).unwrap().len(), 12000);
        wav[40] = 0;
        assert!(board_pcm(&wav).is_none());
        assert!(board_pcm(&wave(&[0; 12000], 22050)).is_none());
        assert!(board_pcm(&wave(&[0; 12001], 16000)).is_none());
        assert!(board_pcm(&[]).is_none());
    }
    #[test]
    fn one_minute_is_the_last_accepted_sample() {
        let mut pcm = vec![0; 1_920_000];
        assert_eq!(board_pcm(&wave(&pcm, 16000)).unwrap().len(), pcm.len());
        pcm.extend([0, 0]);
        assert!(board_pcm(&wave(&pcm, 16000)).is_none());
    }
    #[test]
    fn pcm_header() {
        let wav = wave(&[1, 2, 3, 4], 16000);
        assert_eq!(&wav[24..28], &16000u32.to_le_bytes());
        assert_eq!(&wav[40..], &[4, 0, 0, 0, 1, 2, 3, 4]);
    }
}

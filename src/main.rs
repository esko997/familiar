mod access;
mod agents;
mod client;
mod dispatch;
mod live;
mod mcp;
mod memory;
mod notes;
mod observer;
mod search;
mod server;
mod spoken;
mod store;
mod upstream;
mod watches;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

#[derive(Parser)]
#[command(version, about, name = "familiar")]
struct Options {
    /// File with a private, random bearer token. The token is never a CLI argument.
    #[arg(
        long,
        env = "FAMILIAR_TOKEN_FILE",
        default_value = "data/familiar.token",
        global = true
    )]
    token_file: PathBuf,
    #[arg(
        long,
        env = "FAMILIAR_URL",
        default_value = "http://127.0.0.1:8787",
        global = true
    )]
    url: String,
    /// Trust this PEM certificate exclusively for CLI and MCP connections. Requires HTTPS.
    #[arg(long, env = "FAMILIAR_CA_CERT", global = true)]
    ca_cert: Option<PathBuf>,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Create a private token, refusing to overwrite an existing file.
    Init,
    /// Run the authenticated API.
    Serve(Box<Serve>),
    /// Ask a question or continue a conversation.
    Ask {
        text: String,
        #[arg(short = 'c', long)]
        conversation: Option<String>,
        #[arg(long)]
        request_id: Option<String>,
        #[arg(long)]
        revise_id: Option<String>,
    },
    /// List recent conversations.
    List,
    /// Read a conversation's recent turns, oldest first.
    History { id: String },
    /// Show the server's configured capabilities.
    Status,
    /// Read service activity and timing data with a dashboard token.
    Dashboard,
    /// Read the current agent status and input requests.
    Agents,
    /// List fresh agent labels, hosts, tabs and states from Side2.
    Sessions,
    /// Read recent exchanges shared by the linked pair.
    Recent,
    /// Review the private work digest, preferences, thread settings and inbox.
    Awareness {
        #[command(subcommand)]
        operation: Option<AwarenessCommand>,
    },
    /// Watch a named working agent until its state changes.
    Watch { target: String },
    /// List your watches and pending notices.
    Watches,
    /// Dismiss one notification.
    Ack { id: String },
    /// Drop an active watch.
    Unwatch { id: String },
    /// Accept a specific unexpired proposal after reviewing its text.
    Confirm { id: String },
    /// Reconcile a Side2 dispatch receipt without repeating an action.
    Receipt { id: String },
    /// Discard a specific proposal.
    Cancel { id: String },
    /// Request a drawing. Use images or image to check progress.
    Draw {
        prompt: String,
        #[arg(long)]
        request_id: Option<String>,
    },
    /// List recent permitted image jobs without prompts.
    Images,
    /// Inspect a job or save the completed PNG to a new file.
    Image {
        id: String,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Transcribe a WAV file via the configured recognizer.
    Transcribe { wav: PathBuf },
    /// Write a synthesized WAV to a new file.
    Speak {
        text: String,
        #[arg(short, long)]
        output: PathBuf,
        /// Override the service default for this WAV only.
        #[arg(long)]
        voice: Option<String>,
    },
    /// Serve MCP over stdio using the same authenticated API.
    Mcp,
}

#[derive(Subcommand)]
enum AwarenessCommand {
    /// Recent tool decisions and timings without private content. Owner only.
    Traces,
    /// Get the next page of saved updates using the previous page's next cursor.
    Page { before: String },
    /// Choose quiet, catch_up or notify for one exact thread ID.
    Mode {
        thread: String,
        #[arg(value_parser=["quiet","catch_up","notify"])]
        mode: String,
    },
    /// Remove this saved item and identical reports in the same thread.
    Forget { id: uuid::Uuid },
    /// Dismiss one notice from the shared silent inbox.
    Dismiss { id: uuid::Uuid },
}

#[derive(clap::Args)]
pub struct Serve {
    #[arg(long, env = "FAMILIAR_LISTEN", default_value = "127.0.0.1:8787")]
    listen: SocketAddr,
    /// Serve HTTPS using a PEM certificate chain and matching private key.
    #[arg(long, env = "FAMILIAR_TLS_CERT", requires = "tls_key")]
    tls_cert: Option<PathBuf>,
    #[arg(long, env = "FAMILIAR_TLS_KEY", requires = "tls_cert")]
    tls_key: Option<PathBuf>,
    #[arg(long, env = "FAMILIAR_DB", default_value = "data/familiar.db")]
    database: PathBuf,
    /// Optional private JSON file with scoped bearer credentials.
    #[arg(long, env = "FAMILIAR_DEVICES_FILE")]
    devices_file: Option<PathBuf>,
    /// Private integration directory. Each provider is separately opt-in.
    #[arg(long, env = "FAMILIAR_CONNECTORS")]
    connectors: Option<PathBuf>,
    /// Read-only signed CoreS3 firmware package. Omit to disable updates.
    #[arg(long, env = "FAMILIAR_CORES3_OTA")]
    cores3_ota: Option<PathBuf>,
    /// Base URL including /v1.
    #[arg(long, env = "FAMILIAR_LLM_URL")]
    llm: String,
    /// Full SearXNG /search endpoint. Omit to keep web search disabled.
    #[arg(long, env = "FAMILIAR_SEARXNG_URL")]
    searxng_url: Option<String>,
    /// IANA zone for interpreting dates such as "today".
    #[arg(long, env = "FAMILIAR_TIMEZONE", default_value = "UTC")]
    timezone: String,
    #[arg(long, env = "FAMILIAR_MODEL", default_value = "qwen4-35b-a3b-avalon")]
    model: String,
    /// Let the configured, trusted chat provider interpret requests using native tools.
    #[arg(long, env = "FAMILIAR_CONVERSATIONAL", default_value_t = false)]
    conversational: bool,
    #[arg(long, env = "FAMILIAR_STT_URL")]
    stt: Option<String>,
    #[arg(long, env = "FAMILIAR_TTS_URL")]
    tts: Option<String>,
    /// Full private sd-server /sdapi/v1/txt2img URL. Unset disables rendering.
    #[arg(long, env = "FAMILIAR_IMAGE_URL")]
    image_url: Option<String>,
    /// Directory containing optional local caption and fast-voice workers.
    #[arg(long, env = "FAMILIAR_SPEECH_DIR")]
    speech_dir: Option<PathBuf>,
    #[arg(long, env = "FAMILIAR_VOICE", default_value = "af_heart")]
    voice: String,
    #[arg(long, env="FAMILIAR_TIMEOUT", default_value_t=60, value_parser=clap::value_parser!(u64).range(1..=300))]
    timeout: u64,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    /// User's message, up to 8192 UTF-8 bytes.
    text: String,
    /// ID returned by a previous turn. Omit to start a new conversation.
    #[serde(default)]
    conversation_id: Option<String>,
    /// Optional unique retry key. Reuse only with the exact same input.
    #[serde(default)]
    request_id: Option<String>,
    /// Replace this pending proposal within the same conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revise_id: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct Turn {
    #[serde(skip)]
    verbatim: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    editable: bool,
    conversation_id: String,
    turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    action_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    action_preview: Option<String>,
    text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sources: Vec<search::Source>,
}

pub const AUDIO_LIMIT: usize = 4 * 1024 * 1024;

fn http(timeout: u64, ca_cert: Option<&Path>) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(timeout));
    if let Some(path) = ca_cert {
        let pem = std::fs::read(path)
            .with_context(|| format!("cannot read trusted certificate {}", path.display()))?;
        builder = builder
            .https_only(true)
            .tls_built_in_root_certs(false)
            .add_root_certificate(reqwest::Certificate::from_pem(&pem)?);
    }
    Ok(builder.build()?)
}

fn token(path: &Path) -> Result<String> {
    let value = std::fs::read_to_string(path).with_context(|| {
        format!(
            "cannot read {} (run familiar init on first use)",
            path.display()
        )
    })?;
    let value = value.trim();
    ensure!(
        (32..=256).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_graphic()),
        "invalid token file"
    );
    Ok(value.to_owned())
}

fn initialize(path: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    writeln!(
        file,
        "{}{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    )?;
    eprintln!("Created {}", path.display());
    Ok(())
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    let opts = Options::parse();
    if matches!(opts.command, Action::Init) {
        return initialize(&opts.token_file);
    }
    let secret = token(&opts.token_file)?;
    if let Action::Serve(config) = opts.command {
        return server::run(*config, secret).await;
    }
    let client = client::Client::new(&opts.url, secret, opts.ca_cert.as_deref())?;
    use Action::*;
    let result = match opts.command {
        Ask {
            text,
            conversation,
            request_id,
            revise_id,
        } => serde_json::to_value(
            client
                .ask(&self::Ask {
                    text,
                    conversation_id: conversation,
                    request_id,
                    revise_id,
                })
                .await?,
        )?,
        List => client.get("/v1/conversations").await?,
        History { id } => client.history(&id).await?,
        Watch { target } => client.watch(&target).await?,
        Watches => client.get("/v1/watches").await?,
        Awareness { operation } => client.awareness(operation).await?,
        Ack { id } => client.remove_watch(&id, true).await?,
        Unwatch { id } => client.remove_watch(&id, false).await?,
        Recent => client.get("/v1/recent").await?,
        Sessions => client.get("/v1/agents/sessions").await?,
        Agents => client.get("/v1/agents").await?,
        Dashboard => client.get("/v1/dashboard").await?,
        Status => client.get("/v1/status").await?,
        Draw { prompt, request_id } => client.draw(&prompt, request_id).await?,
        Receipt { id } => client.receipt(&id).await?,
        Confirm { id } => client.decide(&id, true).await?,
        Cancel { id } => client.decide(&id, false).await?,
        Images => client.get("/v1/images").await?,
        Image { id, output } => {
            let id = Uuid::parse_str(&id)?;
            if let Some(file) = output {
                let png = client.png(id).await?;
                std::fs::File::create_new(file)?.write_all(&png)?;
                return Ok(());
            }
            client.get(&format!("/v1/images/{id}")).await?
        }
        Transcribe { wav } => client.transcribe(wav).await?,
        Speak {
            text,
            output,
            voice,
        } => return client.speak(&text, output, voice.as_deref()).await,
        Mcp => return mcp::serve(client).await,
        _ => unreachable!(),
    };
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}

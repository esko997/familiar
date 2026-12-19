//! Switchyard Notes. Only explicit dictation can produce a draft. An append
//! carries the reviewed revision, never the previous contents of the note.
use anyhow::ensure;
use reqwest::{Client, RequestBuilder, StatusCode, Url};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use std::{path::Path, time::Duration};

#[derive(Clone, PartialEq, Eq)]
pub enum Intent {
    Create { title: String, content: String },
    Append { target: String, content: String },
    Invalid,
}

fn strip<'a>(s: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    let separator = |c: char| c.is_whitespace() || matches!(c, ',' | ':' | '.' | '?' | '!');
    prefixes.iter().find_map(|p| {
        let (head, rest) = s.split_at_checked(p.len())?;
        (head.eq_ignore_ascii_case(p) && (rest.is_empty() || rest.starts_with(separator)))
            .then(|| rest.trim_start_matches(separator))
    })
}

const CUES: &[&str] = &[
    "saying",
    "capturing",
    "recording",
    "that says",
    "containing",
    "with the text",
    "that",
];

// A separator keeps the last word of a multi-word title out of the dictation.
fn split_title(s: &str) -> Option<(&str, &str)> {
    let s = strip(s, &["called", "titled", "named"]).unwrap_or(s);
    for (i, ch) in s.char_indices() {
        let rest = &s[i + ch.len_utf8()..];
        let body = if matches!(ch, ',' | ':' | ';' | '—')
            || (ch == '.' && rest.starts_with(char::is_whitespace))
        {
            let rest = rest.trim_start();
            strip(rest, CUES).unwrap_or(rest)
        } else if ch.is_whitespace() {
            let Some(body) = strip(rest, CUES) else {
                continue;
            };
            body
        } else {
            continue;
        };
        let title = s[..i].trim().trim_matches(['"', '“', '”']).trim();
        return Some((title, body.trim()));
    }
    None
}

fn short(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut end = max - 3;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

fn valid(label: &str, content: &str) -> bool {
    label.chars().any(char::is_alphanumeric)
        && label.chars().count() <= 160
        && !label.chars().any(char::is_control)
        && content.chars().any(char::is_alphanumeric)
        && content.len() <= 8192
        && !content
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
}

/// Distinguish malformed Switchyard commands from ordinary conversation, so
/// the caller can offer help locally without sending dictation to the model.
pub fn parse(text: &str) -> Option<Intent> {
    let mut s = text.trim();
    for options in [
        &["hey familiar", "familiar"][..],
        &["please"],
        &["can you", "could you", "would you"],
        &["please"],
    ] {
        s = strip(s, options).unwrap_or(s);
    }
    let append = strip(s, &["append to", "appending to", "add to"]);
    s = append.or_else(|| strip(s, &["make", "take", "create", "write", "record", "save"]))?;
    for options in [&["me"][..], &["a", "the", "my"], &["new"]] {
        s = strip(s, options).unwrap_or(s);
    }
    s = strip(s, &["switchyard note", "switch yard note"]).or_else(|| {
        let rest = strip(s, &["note on", "note in", "note to"])?;
        strip(rest, &["switchyard", "switch yard"])
    })?;

    let (label, content) = if append.is_some() || strip(s, &["called", "titled", "named"]).is_some()
    {
        let Some((label, content)) = split_title(s) else {
            return Some(Intent::Invalid);
        };
        (label.to_owned(), content)
    } else {
        let body = strip(s, CUES).unwrap_or(s);
        let title = body
            .split_whitespace()
            .take(6)
            .collect::<Vec<_>>()
            .join(" ");
        (short(&title, 60), body)
    };
    Some(if !valid(&label, content) {
        Intent::Invalid
    } else if append.is_some() {
        Intent::Append {
            target: label,
            content: content.to_owned(),
        }
    } else {
        Intent::Create {
            title: label,
            content: content.to_owned(),
        }
    })
}

#[derive(Clone)]
pub struct Draft {
    // Display the name the user gave, even if the underlying ID is opaque.
    label: String,
    append: Option<Existing>,
    content: String,
}

#[derive(Clone)]
struct Existing {
    id: String,
    revision: String,
}

impl Draft {
    fn action(&self) -> &'static str {
        if self.append.is_some() {
            "Append to"
        } else {
            "Create"
        }
    }

    pub fn summary(&self) -> String {
        short(
            &format!(
                "{} {} - {}",
                self.action(),
                short(&self.label, 60),
                self.content.replace(['\r', '\n', '\t'], " ")
            ),
            150,
        )
    }

    pub fn review(&self) -> String {
        let id = match &self.append {
            Some(existing) if self.label != existing.id => format!(" ({})", existing.id),
            _ => String::new(),
        };
        format!("{} {}{id}\n\n{}", self.action(), self.label, self.content)
    }
}

#[derive(Debug)]
pub enum Problem {
    Invalid,
    Missing,
    Ambiguous,
    Conflict,
    Denied,
    Unavailable,
    Uncertain,
    TooLarge,
}

impl Problem {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Invalid => "Say the note name, then saying, then the text to save.",
            Self::Missing => "I couldn't find that Switchyard note.",
            Self::Ambiguous => "Several notes match. Please use the exact note ID.",
            Self::Conflict => "The note changed. Please review it and try again.",
            Self::Denied => "Switchyard denied access to Notes.",
            Self::Unavailable => "Switchyard Notes is unavailable.",
            Self::Uncertain => "I couldn't verify the save. Check Switchyard before trying again.",
            Self::TooLarge => "Adding that text would exceed the note size limit.",
        }
    }
}

#[derive(Deserialize)]
struct Index {
    notes: Vec<Metadata>,
}
#[derive(Deserialize)]
struct Metadata {
    id: String,
    title: String,
    revision: String,
}
#[derive(Deserialize)]
struct Note {
    id: String,
    content: String,
    revision: String,
}
pub struct Receipt {
    pub id: String,
}

/// Switchyard accepts a restricted filename stem. It also strips a trailing
/// .md from path parameters, so never reinterpret an ID with that suffix.
fn safe_id(id: &str) -> bool {
    id.len() <= 128
        && !id.ends_with(".md")
        && !id.contains("..")
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

fn resolve(index: Index, target: &str) -> Result<Metadata, Problem> {
    let key = |s: &str| {
        s.to_lowercase()
            .replace(['-', '_'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let explicit = strip(target, &["id"]);
    let requested = key(target);
    let mut matches = index.notes.into_iter().filter(|n| match explicit {
        Some(id) => n.id.eq_ignore_ascii_case(id),
        None => key(&n.id) == requested || key(&n.title) == requested,
    });
    let note = matches.next().ok_or(Problem::Missing)?;
    if matches.next().is_some() {
        return Err(Problem::Ambiguous);
    }
    if !safe_id(&note.id) || note.revision.is_empty() {
        return Err(Problem::Unavailable);
    }
    Ok(note)
}

// Match Switchyard's native append behavior while preserving existing bytes.
fn append_text(existing: &mut String, text: &str) -> Result<(), Problem> {
    if !existing.is_empty() && !existing.ends_with('\n') {
        existing.push('\n');
    }
    existing.push_str(text);
    if !existing.ends_with('\n') {
        existing.push('\n');
    }
    if existing.len() > 1024 * 1024 {
        return Err(Problem::TooLarge);
    }
    Ok(())
}

pub struct Notes {
    client: Client,
    endpoint: String,
    token: String,
}

impl Notes {
    pub fn open(url: &str, token_file: &Path, ca: &Path) -> anyhow::Result<Self> {
        let origin = Url::parse(url)?;
        ensure!(
            origin.scheme() == "https"
                && origin.has_host()
                && origin.path() == "/"
                && origin.username().is_empty()
                && origin.password().is_none()
                && origin.query().is_none()
                && origin.fragment().is_none(),
            "expected Switchyard HTTPS origin"
        );
        let token = crate::token(token_file)?;
        ensure!(
            token.strip_prefix("sy1_").is_some_and(|key| key.len() == 43
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))),
            "invalid Switchyard credential"
        );
        let client = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .tls_built_in_root_certs(false)
            .add_root_certificate(reqwest::Certificate::from_pem(&std::fs::read(ca)?)?)
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self {
            client,
            endpoint: format!("{origin}api/notes"),
            token,
        })
    }

    async fn request<T: DeserializeOwned>(
        &self,
        req: RequestBuilder,
        write: bool,
    ) -> Result<T, Problem> {
        let failure = || {
            if write {
                Problem::Uncertain
            } else {
                Problem::Unavailable
            }
        };
        let mut response = req
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|_| failure())?;
        match response.status() {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(Problem::Denied),
            StatusCode::NOT_FOUND => return Err(Problem::Missing),
            StatusCode::CONFLICT => return Err(Problem::Conflict),
            StatusCode::PAYLOAD_TOO_LARGE => return Err(Problem::TooLarge),
            StatusCode::OK | StatusCode::CREATED => {}
            _ => return Err(failure()),
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| failure())? {
            if bytes.len() + chunk.len() > 8 * 1024 * 1024 {
                return Err(failure());
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| failure())
    }

    pub async fn prepare(&self, intent: Intent) -> Result<Draft, Problem> {
        match intent {
            Intent::Create { title, content } if valid(&title, &content) => Ok(Draft {
                label: title,
                append: None,
                content,
            }),
            Intent::Append { target, content } if valid(&target, &content) => {
                let index = self.request(self.client.get(&self.endpoint), false).await?;
                let note = resolve(index, &target)?;
                Ok(Draft {
                    label: target,
                    append: Some(Existing {
                        id: note.id,
                        revision: note.revision,
                    }),
                    content,
                })
            }
            _ => Err(Problem::Invalid),
        }
    }

    pub async fn execute(&self, draft: &Draft, id: &str) -> Result<Receipt, Problem> {
        let (request, expected_id, expected_content) = if let Some(existing) = &draft.append {
            let url = format!("{}/{}", self.endpoint, existing.id);
            let mut note: Note = self.request(self.client.get(&url), false).await?;
            if note.id != existing.id || note.revision != existing.revision {
                return Err(Problem::Conflict);
            }
            append_text(&mut note.content, &draft.content)?;
            (
                self.client
                    .post(url)
                    .json(&json!({"content":note.content,"expected_revision":existing.revision})),
                note.id,
                note.content,
            )
        } else {
            let slug = format!("familiar-{id}");
            if !safe_id(&slug) {
                return Err(Problem::Invalid);
            }
            // Send the completed Markdown explicitly. This keeps the chosen
            // title even if dictation starts with its own Markdown heading.
            let content = format!("# {}\n\n{}", draft.label, draft.content);
            (
                self.client.post(&self.endpoint).json(&json!({
                    "title":draft.label, "content":content, "slug":slug
                })),
                slug,
                content,
            )
        };
        let saved: Note = self.request(request, true).await?;
        if saved.id != expected_id || saved.revision.is_empty() || saved.content != expected_content
        {
            return Err(Problem::Uncertain);
        }
        Ok(Receipt { id: saved.id })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_switchyard_commands_preserve_dictation() {
        let text = "Investigate $FOOBAR, do not change it.";
        for name in [
            "Please append to the Switchyard note LILAC saying",
            "Append to my Switch Yard note LILAC,",
            "Could you please add to the note in Switchyard named LILAC:",
            "Hey Familiar, please append to Switchyard note LILAC.",
        ] {
            assert!(
                parse(&format!("{name} {text}"))
                    == Some(Intent::Append {
                        target: "LILAC".into(),
                        content: text.into()
                    })
            );
        }
        assert!(
            parse(&format!(
                "Please make a note on Switchyard capturing {text}"
            )) == Some(Intent::Create {
                title: text.into(),
                content: text.into()
            })
        );
        assert!(
            parse("Create a new Switchyard note called Quiet hours saying Keep the fan low.")
                == Some(Intent::Create {
                    title: "Quiet hours".into(),
                    content: "Keep the fan low.".into()
                })
        );
    }

    #[test]
    fn ignore_discussion_and_reject_incomplete_dictation() {
        for s in [
            "Don't make a note on Switchyard saying hi",
            "How do I append to a Switchyard note?",
            "Make a note of the time",
            "“Make a Switchyard note saying hi”",
            "Find the Switchyard note called Travel",
            "Create a Switchyard notebook",
            "こんにちは",
        ] {
            assert!(parse(s).is_none(), "{s}");
        }
        for s in [
            "Append to Switchyard note LILAC OS",
            "Create a Switchyard note titled Mystery",
            "Append to my Switchyard note LILAC saying",
            "Please make a note on Switchyard.",
            "Make a Switchyard note saying hi\0there",
        ] {
            assert!(parse(s) == Some(Intent::Invalid), "{s}");
        }
    }

    #[test]
    fn no_partial_matches_or_ambiguous_targets() {
        let page = |id: &str, title: &str| Metadata {
            id: id.into(),
            title: title.into(),
            revision: "v1".into(),
        };
        let index = || Index {
            notes: vec![page("lilac-dev", "LILAC"), page("lilac", "Other")],
        };
        assert!(matches!(resolve(index(), "Lilac"), Err(Problem::Ambiguous)));
        assert!(matches!(resolve(index(), "Lil"), Err(Problem::Missing)));
        assert_eq!(resolve(index(), "ID lilac").unwrap().id, "lilac");
        assert_eq!(resolve(index(), "Lilac Dev").unwrap().id, "lilac-dev");
        for id in [
            "",
            "a..b",
            ".hidden",
            "a.md",
            "x/y",
            "foo?x",
            "a#fragment",
            "x%2fy",
            "../notes",
        ] {
            assert!(matches!(
                resolve(
                    Index {
                        notes: vec![page(id, "LILAC")]
                    },
                    "LILAC"
                ),
                Err(Problem::Unavailable)
            ));
        }
    }

    #[test]
    fn append_preserves_markdown_and_enforces_size() {
        for (prev, add, expected) in [
            ("", "one", "one\n"),
            ("one", "two\n", "one\ntwo\n"),
            ("# hi\n\n", "* $FOOBAR", "# hi\n\n* $FOOBAR\n"),
        ] {
            let mut content = prev.to_owned();
            append_text(&mut content, add).unwrap();
            assert_eq!(content, expected);
        }
        assert!(matches!(
            append_text(&mut "é".repeat(512 * 1024), "x"),
            Err(Problem::TooLarge)
        ));
    }

    #[test]
    fn summary_is_utf8_bounded_review_is_complete() {
        let draft = Draft {
            label: "LILAC".into(),
            append: Some(Existing {
                id: "lilac-2".into(),
                revision: "SECRET".into(),
            }),
            content: "💻 résumé\n".repeat(50),
        };
        assert!(draft.summary().starts_with("Append to LILAC"));
        assert!(draft.summary().len() <= 150);
        assert!(!draft.summary().contains('\n'));
        assert!(draft.review().contains("lilac-2"));
        assert!(!draft.review().contains("SECRET"));
        assert!(draft.review().ends_with(&draft.content));
    }
}

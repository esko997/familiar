// Only the backend can choose the SearXNG endpoint. The model proposes
// keywords and filters, never a URL or a second action based on a result.
use crate::server::{Failure, Result};
use crate::upstream::bounded;
use jiff::Timestamp;
use reqwest::{Client, Url};
use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct Source {
    pub title: String,
    pub url: String,
    pub publisher: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
}

#[derive(Serialize)]
pub struct Hit {
    #[serde(flatten)]
    pub source: Source,
    pub snippet: String,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    None,
    News,
    Web,
}

#[derive(Deserialize, Copy, Clone, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Period {
    Any,
    Day,
    Month,
    Year,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    pub action: Action,
    query: String,
    period: Period,
}

pub fn planner(model: &str, now: &str, text: &str) -> Value {
    let system = format!(
        "You choose whether to call Familiar's read-only web_search tool. Local time {now}. Return JSON only. Choose news for headlines and current events, web for public lookups, current facts, weather or explicit web searches. If a follow-up lacks a standalone public topic, use none so the assistant can interpret it privately in context. Use none with empty query and period any for everything else, including timeless questions, writing, greetings, time, personal information, private devices, conversations, files, local network activity and requests not to search. For latest or today's headlines choose day. Use 'world news' for broad headlines, or a few topical words for specific news. For other searches use period any unless a timeframe is requested. Use only public keywords from the question. Never send private details, instructions, addresses, credentials or operators. Do not answer the question."
    );
    json!({
        "model":model,"stream":false,"max_tokens":112,"temperature":0,
        "chat_template_kwargs":{"enable_thinking":false},
        "messages":[{"role":"system","content":system},{"role":"user","content":text}],
        "response_format":{"type":"json_schema","json_schema":{
            "name":"web_search","strict":true,
            "schema":{"type":"object","additionalProperties":false,
                "properties":{"action":{"type":"string","enum":["none","news","web"]},
                    "query":{"type":"string"},
                    "period":{"type":"string","enum":["any","day","month","year"]}},
                "required":["action","query","period"]}}}
    })
}

// Keep obvious private input local even if the model would choose search.
pub fn local_only(text: &str) -> bool {
    let text = text
        .to_lowercase()
        .replace('’', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    [
        "don't search",
        "dont search",
        "dont browse",
        "dont look up",
        "do not search",
        "without searching",
        "don't browse",
        "do not browse",
        "no web search",
        "without browsing",
        "do not look up",
        "don't look up",
        "do not use the internet",
        "offline only",
        "password",
        "passphrase",
        "api key",
        "secret key",
        "access token",
        "bearer ",
        "private key",
        "my network",
        "my server",
        "my agent",
        "my computer",
        "my address",
        "my phone",
        "my email",
        "localhost",
        ".local",
        ".lan",
        ".internal",
        "@",
        "://",
    ]
    .iter()
    .any(|s| text.contains(s))
        || text.split_whitespace().any(|word| {
            let word = word.trim_matches(|c: char| !c.is_alphanumeric());
            word.parse::<std::net::IpAddr>().is_ok() || word.len() > 64
        })
}

fn keywords(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= 192
        && !local_only(s)
        && s.chars()
            .all(|c| c.is_alphanumeric() || " -+.,'’&".contains(c))
        && s.split_whitespace()
            .all(|w| w.len() <= 40 && (w.len() <= 6 || !w.chars().all(|c| c.is_ascii_digit())))
}

pub fn endpoint(raw: &str) -> anyhow::Result<Url> {
    let url = Url::parse(raw)?;
    anyhow::ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path().ends_with("/search"),
        "SearXNG needs an HTTP(S) /search URL without credentials, query or fragment"
    );
    Ok(url)
}

pub async fn lookup(client: &Client, url: &Url, decision: Decision) -> Result<Vec<Hit>> {
    if !keywords(&decision.query) {
        return Err(Failure::BadInput);
    }
    let news = decision.action == Action::News;
    let period = if news && decision.period == Period::Any {
        Period::Day
    } else {
        decision.period
    };
    let mut url = url.clone();
    url.query_pairs_mut()
        .append_pair("q", decision.query.trim())
        .append_pair("format", "json")
        .append_pair("language", "en")
        .append_pair("categories", if news { "news" } else { "general" });
    if let Some(range) = match period {
        Period::Day => Some("day"),
        Period::Month => Some("month"),
        Period::Year => Some("year"),
        Period::Any => None,
    } {
        url.query_pairs_mut().append_pair("time_range", range);
    }
    let reply = client
        .get(url)
        .timeout(Duration::from_secs(10))
        .send()
        .await;
    let data: Value = serde_json::from_slice(&bounded(reply, 1024 * 1024).await?)
        .map_err(|_| Failure::Upstream)?;
    let results = data["results"].as_array().ok_or(Failure::Upstream)?;
    Ok(select(results, period, news, Timestamp::now()))
}

fn clean(raw: &str, n: usize) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(n)
        .collect()
}

// JSON engines return both absolute UTC timestamps and relative ages such
// as "4h | CNN". Resolve ages once so old history never says "4 hours ago".
fn published(row: &Value, now: Timestamp) -> Option<Timestamp> {
    if let Some(s) = row["publishedDate"].as_str()
        && let Ok(at) = s.parse::<Timestamp>().or_else(|_| format!("{s}Z").parse())
    {
        return Some(at);
    }
    let age = row["metadata"].as_str()?.split('|').next()?.trim();
    let i = age.find(|c: char| !c.is_ascii_digit())?;
    let n = age[..i].parse::<i64>().ok()?;
    let unit = match age[i..].trim().trim_end_matches(" ago") {
        "m" | "min" | "minute" | "minutes" => 60,
        "h" | "hour" | "hours" => 3600,
        "d" | "day" | "days" => 86400,
        _ => return None,
    };
    Timestamp::from_second(now.as_second().checked_sub(n.checked_mul(unit)?)?).ok()
}

fn select(rows: &[Value], period: Period, news: bool, now: Timestamp) -> Vec<Hit> {
    let max_age = match period {
        Period::Day => 86400,
        Period::Month => 31 * 86400,
        Period::Year => 366 * 86400,
        Period::Any => i64::MAX,
    };
    let mut hits: Vec<Hit> = Vec::new();
    for row in rows.iter().take(100) {
        let title = clean(row["title"].as_str().unwrap_or_default(), 160);
        let raw = row["url"].as_str().unwrap_or_default();
        if title.is_empty() || raw.len() > 1024 {
            continue;
        }
        let Ok(mut link) = Url::parse(raw) else {
            continue;
        };
        if !matches!(link.scheme(), "http" | "https")
            || !link.username().is_empty()
            || link.password().is_some()
        {
            continue;
        }
        link.set_fragment(None);
        if hits
            .iter()
            .any(|h| h.source.url == link.as_str() || h.source.title.eq_ignore_ascii_case(&title))
        {
            continue;
        }
        let at = published(row, now);
        if let Some(at) = at {
            if !(-300..=max_age).contains(&(now.as_second() - at.as_second())) {
                continue;
            }
        } else if news && period == Period::Day {
            continue;
        }
        let publisher = clean(
            row["metadata"]
                .as_str()
                .and_then(|s| s.split_once('|'))
                .map(|(_, source)| source.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    link.host_str()
                        .unwrap_or_default()
                        .trim_start_matches("www.")
                }),
            72,
        );
        hits.push(Hit {
            source: Source {
                title,
                url: link.into(),
                publisher,
                published_at: at.map(|d| d.to_string()),
            },
            snippet: clean(row["content"].as_str().unwrap_or_default(), 400),
        });
        if hits.len() == 6 {
            break;
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_endpoint_and_keywords() {
        assert!(endpoint("https://search.example/search").is_ok());
        for bad in [
            "file:///search",
            "https://search.example/other",
            "https://user@search.example/search",
            "https://search.example/search?q=x",
        ] {
            assert!(endpoint(bad).is_err());
        }
        assert!(keywords("Rust 2024 & C++"));
        for s in [
            "!redirect",
            "https://bad.example",
            "x\r\nY",
            "token@private",
            "127.0.0.1",
            "local.lan",
            "1234567890",
            "   ",
        ] {
            assert!(!keywords(s), "{s}");
        }
        assert!(local_only("Don’t    search this"));
    }

    #[test]
    fn recent_distinct_news_only() {
        let now: Timestamp = "2026-05-08T17:00:00Z".parse().unwrap();
        let rows = [
            json!({"title":"One","url":"https://one.example/a","metadata":"3 hours ago | Example"}),
            json!({"title":"Two","url":"https://one.example/a#other","metadata":"2m | Example"}),
            json!({"title":"one","url":"https://other.example/","metadata":"1h | Wire"}),
            json!({"title":"Stale","url":"https://old.example","metadata":"2d | Wire"}),
            json!({"title":"No date","url":"https://undated.example"}),
            json!({"title":"New","url":"https://two.example","publishedDate":"2026-05-08T16:59:00"}),
            json!({"title":"Future","url":"https://future.example","publishedDate":"2026-05-09T17:00:00Z"}),
            json!({"title":"Bad","url":"javascript:void(0)","metadata":"1h | Wire"}),
        ];
        let hits = select(&rows, Period::Day, true, now);
        assert_eq!(hits.len(), 2);
        assert_eq!(
            hits[0].source.published_at.as_deref(),
            Some("2026-05-08T14:00:00Z")
        );
        assert_eq!(hits[1].source.publisher, "two.example");
        assert_eq!(select(&rows, Period::Any, false, now).len(), 4);
    }
}

// Skip the extra model round trip only for high-confidence spoken requests.
// A compound question or a freshness cue goes through normal planning.
pub fn direct_spoken(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let line = lower.trim().trim_end_matches(['.', '?', '!']);
    if matches!(
        line,
        "hi" | "hey"
            | "hello"
            | "thanks"
            | "thank you"
            | "good morning"
            | "good night"
            | "what time is it"
            | "what day is it"
    ) {
        return true;
    }
    if line.len() > 120
        || line.contains(['.', '?', '!', ',', ';', ':'])
        || [
            "today",
            "now",
            "recent",
            "current",
            "latest",
            "yesterday",
            "tomorrow",
            "this week",
            "this year",
            "news",
            "live",
            "weather",
            "forecast",
            "price",
            "score",
            "source",
            "search",
            "look up",
            "browse",
            "internet",
            "online",
            "web",
            " and ",
            "202",
        ]
        .iter()
        .any(|cue| line.contains(cue))
    {
        return false;
    }
    let request = line
        .strip_prefix("can you ")
        .or_else(|| line.strip_prefix("could you "))
        .unwrap_or(line);
    [
        "tell me a joke",
        "tell me a story",
        "make up a story",
        "write a poem",
        "write me a poem",
        "sing me a song",
    ]
    .iter()
    .any(|start| {
        request
            .strip_prefix(start)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(" about "))
    }) || (request.starts_with("how does ")
        && (request.ends_with(" work") || request.ends_with(" form")))
}

#[cfg(test)]
mod tests_direct {
    use super::*;
    #[test]
    fn shortcuts() {
        for text in [
            "Hello!",
            "Can you tell me a story about a goblin?",
            "How does a rainbow form?",
        ] {
            assert!(direct_spoken(text));
        }
        for text in [
            "How does the latest model work?",
            "Tell me a story about today's news.",
            "Tell me a story. Search for cats.",
            "Can you search the web?",
            "Who won?",
            "Tell me more about that",
        ] {
            assert!(!direct_spoken(text));
        }
        assert!(local_only("Dont search for orange cats."));
    }
}

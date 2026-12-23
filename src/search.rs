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
    Week,
    #[serde(rename = "this_week")]
    ThisWeek,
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
        "You choose whether to call Familiar's read-only web_search tool. Local time {now}. Return JSON only. Choose news for headlines and current events, web for public lookups, current facts, weather, explicit searches or a standalone public fact you are unsure about. If a follow-up lacks a standalone public topic, use none so the assistant can interpret it privately in context. Use none with empty query and period any for everything else, including stable facts you know, writing, greetings, time, personal information, private devices, conversations, files, local network activity and requests not to search. For this week choose this_week (since Monday). For the past week or last seven days choose week. For latest or today's headlines choose day. Use 'world news' for broad headlines, or a few topical words for specific news. For other searches use period any unless a timeframe is requested. Use only public keywords from the question. Never send private details, instructions, addresses, credentials or operators. Do not answer the question."
    );
    json!({
        "model":model,"stream":false,"temperature":0,
        "messages":[{"role":"system","content":system},{"role":"user","content":text}],
        "response_format":{"type":"json_schema","json_schema":{
            "name":"web_search","strict":true,
            "schema":{"type":"object","additionalProperties":false,
                "properties":{"action":{"type":"string","enum":["none","news","web"]},
                    "query":{"type":"string"},
                    "period":{"type":"string","enum":["any","day","week","this_week","month","year"]}},
                "required":["action","query","period"]}}}
    })
}

// High-confidence general briefings do not require a model to decide twice
// whether to search. Match the entire request and send only a fixed topic.
// Topical headlines and ambiguous references go through normal routing.
pub fn briefing(text: &str) -> Option<Decision> {
    let lower = text
        .trim()
        .trim_end_matches(['?', '.', '!'])
        .to_ascii_lowercase()
        .replace('’', "'");
    let request = lower.strip_prefix("please ").unwrap_or(&lower);
    let request = request
        .strip_prefix("can you ")
        .or_else(|| request.strip_prefix("could you "))
        .unwrap_or(request);
    let topic = [
        "give me some info on ",
        "tell me about ",
        "give me ",
        "what are ",
        "what's in ",
        "what's ",
    ]
    .into_iter()
    .find_map(|p| request.strip_prefix(p))
    .unwrap_or(request);
    let topic = topic.strip_prefix("the ").unwrap_or(topic);
    let (topic, period) = if let Some(t) = topic.strip_prefix("this week's ") {
        (t, Period::ThisWeek)
    } else if let Some(t) = topic
        .strip_suffix(" from this week")
        .or_else(|| topic.strip_suffix(" this week"))
    {
        (t, Period::ThisWeek)
    } else if let Some(t) = topic
        .strip_suffix(" from the past week")
        .or_else(|| topic.strip_suffix(" from the last seven days"))
    {
        (t, Period::Week)
    } else {
        (
            topic
                .strip_prefix("today's ")
                .or_else(|| topic.strip_prefix("latest "))
                .or_else(|| topic.strip_suffix(" today"))
                .unwrap_or(topic),
            Period::Day,
        )
    };
    let noun = topic
        .strip_prefix("top ")
        .or_else(|| topic.strip_prefix("some "))
        .unwrap_or(topic);
    matches!(noun, "headlines" | "news" | "news stories" | "world news").then(|| Decision {
        action: Action::News,
        query: "world news".into(),
        period,
    })
}

// Use the same source vocabulary for a public search and a private work
// answer. The turn that actually produced the evidence chooses the handler.
pub fn asks_for_source(text: &str) -> bool {
    let lower = text
        .trim()
        .trim_end_matches(['?', '.', '!'])
        .to_lowercase()
        .replace('’', "'");
    let t = lower.strip_suffix(" again").unwrap_or(&lower);
    let t = t.strip_prefix("please ").unwrap_or(t);
    matches!(
        t,
        "how do you know"
            | "how do you know that"
            | "how did you know"
            | "how did you know that"
            | "where did you get that"
            | "where did you get that from"
            | "what is your source"
            | "what's your source"
            | "what was your source"
            | "what are your sources"
            | "what were your sources"
            | "what sources did you use"
            | "what was the source for that"
            | "what is the source for that"
            | "what's the source for that"
            | "where did that come from"
            | "which sources did you use"
            | "sources"
            | "when did you check"
            | "when did you last check"
            | "when did you see that"
            | "when was that reported"
            | "when did you hear that"
            | "how old is that report"
    )
}

// Answer from the preceding turn on this device. A tool-capable model should
// never have to guess a citation or re-run a search to explain an earlier one.
pub fn provenance(text: &str, previous: &Value, zone: &jiff::tz::TimeZone) -> Option<String> {
    let sources = previous["sources"].as_array()?;
    if !asks_for_source(text) {
        return None;
    }
    let when = Timestamp::from_second(previous["created_at"].as_i64()?)
        .ok()?
        .to_zoned_datetime(zone.clone());
    // Quote only validated domains. Do not copy instructions from untrusted
    // publisher labels, URLs, snippets or titles into conversation history.
    let mut sites = Vec::new();
    for source in sources {
        let url = Url::parse(source["url"].as_str()?).ok()?;
        if let Some(domain) = url.domain() {
            let site = domain.trim_start_matches("www.");
            if site.len() <= 80 && !sites.iter().any(|s| s == site) {
                sites.push(site.to_owned());
            }
        }
        if sites.len() == 3 {
            break;
        }
    }
    if sites.is_empty() {
        return None;
    }
    Some(format!(
        "My web search on {} returned results from {}.",
        when.strftime("%B %-d at %-I:%M %p"),
        sites.join(", ")
    ))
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

pub async fn query_tool(
    client: &Client,
    url: &Url,
    query: &str,
    category: &str,
    period: &str,
    zone: &jiff::tz::TimeZone,
) -> Result<Vec<Hit>> {
    let action = if category.eq_ignore_ascii_case("news") {
        Action::News
    } else {
        Action::Web
    };
    let period = match period.to_ascii_lowercase().as_str() {
        "day" => Period::Day,
        "week" => Period::Week,
        "this_week" => Period::ThisWeek,
        "month" => Period::Month,
        "year" => Period::Year,
        _ => Period::Any,
    };
    lookup(
        client,
        url,
        Decision {
            action,
            query: query.trim().to_owned(),
            period,
        },
        zone,
    )
    .await
}

pub async fn lookup(
    client: &Client,
    url: &Url,
    decision: Decision,
    zone: &jiff::tz::TimeZone,
) -> Result<Vec<Hit>> {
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
        // SearXNG has no weekly filter. Narrow the month results locally.
        Period::Week | Period::ThisWeek | Period::Month => Some("month"),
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
    Ok(select(results, period, news, Timestamp::now(), zone))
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

fn select(
    rows: &[Value],
    period: Period,
    news: bool,
    now: Timestamp,
    zone: &jiff::tz::TimeZone,
) -> Vec<Hit> {
    let max_age = match period {
        Period::Day => 86400,
        Period::Week => 7 * 86400,
        Period::ThisWeek => {
            let local = now.to_zoned_datetime(zone.clone());
            let days = local.weekday().to_monday_zero_offset();
            let Ok(monday) = local
                .checked_sub(jiff::Span::new().days(days))
                .and_then(|d| d.start_of_day())
            else {
                return vec![];
            };
            now.as_second() - monday.timestamp().as_second()
        }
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
        } else if (news && period == Period::Day)
            || matches!(period, Period::Week | Period::ThisWeek)
        {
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
        if hits.len() == 8 {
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
    fn general_briefings_are_standalone_and_public() {
        for question in [
            "What are this week’s top news stories?",
            "Can you give me some info on news stories from this week?",
            "Headlines this week",
        ] {
            let d = briefing(question).unwrap();
            assert_eq!(d.query, "world news");
            assert!(d.period == Period::ThisWeek && d.action == Action::News);
        }
        assert!(briefing("Today's headlines").unwrap().period == Period::Day);
        assert!(briefing("News from the past week").unwrap().period == Period::Week);
        for text in [
            "Don’t search for news this week",
            "Write fake headlines",
            "News on my server",
            "What about the second story?",
            "News from Weatherford",
            "Say ‘news’",
            "News. And my password?",
        ] {
            assert!(briefing(text).is_none());
        }
    }

    #[test]
    fn calendar_week_and_rolling_week_are_distinct() {
        let now: Timestamp = "2026-12-22T13:00:00Z".parse().unwrap();
        let zone = jiff::tz::TimeZone::get("America/New_York").unwrap();
        let rows = [
            json!({"title":"Monday", "url":"https://a.example", "publishedDate":"2026-12-21T05:00:00Z"}),
            json!({"title":"Sunday", "url":"https://b.example", "publishedDate":"2026-12-21T04:59:59Z"}),
            json!({"title":"Rolling", "url":"https://c.example", "metadata":"7d | Example"}),
            json!({"title":"Stale", "url":"https://d.example", "metadata":"8d | Example"}),
            json!({"title":"No date", "url":"https://e.example"}),
        ];
        let this_week = select(&rows, Period::ThisWeek, true, now, &zone);
        assert_eq!(this_week.len(), 1);
        assert_eq!(this_week[0].source.title, "Monday");
        assert_eq!(select(&rows, Period::Week, true, now, &zone).len(), 3);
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
        let hits = select(&rows, Period::Day, true, now, &jiff::tz::TimeZone::UTC);
        assert_eq!(hits.len(), 2);
        assert_eq!(
            hits[0].source.published_at.as_deref(),
            Some("2026-05-08T14:00:00Z")
        );
        assert_eq!(hits[1].source.publisher, "two.example");
        assert_eq!(
            select(&rows, Period::Any, false, now, &jiff::tz::TimeZone::UTC).len(),
            4
        );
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

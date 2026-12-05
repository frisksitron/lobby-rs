//! 7TV v3 public API client: searches emotes via GraphQL and looks up individual emotes or emote
//! sets from pasted 7TV URLs / IDs. Runtime-agnostic: every IO call spawns on the client runtime
//! and returns a [`ClientTask`].

use std::time::Duration;

use lobby_protocol::{EmoteAdd, EmoteName, SevenTvId, limits};
use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;

use crate::ClientTask;

const SEVENTV_GQL_URL: &str = "https://7tv.io/v3/gql";
const SEVENTV_EMOTE_URL: &str = "https://7tv.io/v3/emotes";
const SEVENTV_SET_URL: &str = "https://7tv.io/v3/emote-sets";
const SEVENTV_TIMEOUT: Duration = Duration::from_secs(12);
const SEARCH_LIMIT_MAX: u32 = 40;

const SEARCH_GQL: &str = r#"query SearchEmotes($query: String!, $limit: Int, $sort: Sort) {
  emotes(query: $query, limit: $limit, sort: $sort) {
    items {
      id
      name
      animated
      host {
        files {
          name
          format
          width
          height
        }
      }
    }
  }
}"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SevenTvEmote {
    pub id: SevenTvId,
    pub name: String,
    pub width: u16,
    pub height: u16,
    pub animated: bool,
}

impl SevenTvEmote {
    /// Converts this 7TV emote into a validated Lobby `EmoteAdd`, sanitizing its name when needed.
    pub fn into_add(self, custom_name: Option<EmoteName>) -> Option<EmoteAdd> {
        let name = custom_name.or_else(|| sanitize_emote_name(&self.name))?;
        Some(EmoteAdd {
            name,
            seven_tv_id: self.id,
            width: self.width.clamp(1, limits::EMOTE_MAX_EDGE),
            height: self.height.clamp(1, limits::EMOTE_MAX_EDGE),
            animated: self.animated,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SevenTvLookup {
    Emote(SevenTvEmote),
    Set {
        name: String,
        emotes: Vec<SevenTvEmote>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SevenTvError {
    #[error("Could not reach 7TV")]
    Network,
    #[error("7TV timed out")]
    Timeout,
    #[error("Not found on 7TV")]
    NotFound,
    #[error("7TV rate limited the request; try again in a moment")]
    RateLimited,
    #[error("Unexpected answer from 7TV")]
    Unexpected,
    #[error("Enter a 7TV emote link, emote-set link, or ID")]
    InvalidInput,
}

#[derive(Clone)]
pub struct SevenTvClient {
    rt: Handle,
    http: reqwest::Client,
}

impl SevenTvClient {
    pub(crate) fn new(rt: Handle, http: reqwest::Client) -> Self {
        Self { rt, http }
    }

    /// Searches 7TV emotes sorted by popularity. An empty query returns popular/trending emotes.
    pub fn search(
        &self,
        query: impl Into<String>,
        limit: u32,
    ) -> ClientTask<Result<Vec<SevenTvEmote>, SevenTvError>> {
        let http = self.http.clone();
        let query = query.into();
        let limit = limit.clamp(1, SEARCH_LIMIT_MAX);
        ClientTask::spawn(
            &self.rt,
            async move { search_gql(&http, &query, limit).await },
        )
    }

    /// Looks up a pasted 7TV emote URL (`https://7tv.app/emotes/...`), emote-set URL
    /// (`https://7tv.app/emote-sets/...`), `"global"`, or a raw 7TV ID.
    pub fn lookup(&self, input: &str) -> ClientTask<Result<SevenTvLookup, SevenTvError>> {
        let Some(target) = parse_target(input) else {
            return ClientTask::ready(Err(SevenTvError::InvalidInput));
        };
        let http = self.http.clone();
        ClientTask::spawn(&self.rt, async move {
            match target {
                ParsedTarget::Emote(id) => fetch_emote(&http, &id).await.map(SevenTvLookup::Emote),
                ParsedTarget::Set(id) => fetch_set(&http, &id).await,
                ParsedTarget::Global => fetch_set(&http, "global").await,
                ParsedTarget::AmbiguousId(id) => match fetch_emote(&http, &id).await {
                    Ok(emote) => Ok(SevenTvLookup::Emote(emote)),
                    Err(SevenTvError::NotFound) => fetch_set(&http, &id).await,
                    Err(err) => Err(err),
                },
            }
        })
    }
}

/// Returns true when `input` looks like a pasted 7TV URL or emote/set ID rather than a search term.
pub fn looks_like_url_or_id(input: &str) -> bool {
    parse_target(input).is_some()
}

/// Turns a 7TV emote display name into a valid Lobby [`EmoteName`] (`[A-Za-z0-9_-]`, 1–32 chars).
pub fn sanitize_emote_name(raw: &str) -> Option<EmoteName> {
    let mut out = String::with_capacity(raw.len().min(32));
    for c in raw.trim().chars() {
        if out.len() >= *limits::EMOTE_NAME_LEN.end() {
            break;
        }
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
        } else if c.is_whitespace() && !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    EmoteName::parse(trimmed).ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ParsedTarget {
    Emote(String),
    Set(String),
    Global,
    AmbiguousId(String),
}

fn parse_target(input: &str) -> Option<ParsedTarget> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    if s.eq_ignore_ascii_case("global") {
        return Some(ParsedTarget::Global);
    }
    let stripped = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or(s);
    let stripped = stripped.strip_prefix("www.").unwrap_or(stripped);
    if let Some(rest) = stripped
        .strip_prefix("7tv.app/")
        .or_else(|| stripped.strip_prefix("old.7tv.app/"))
    {
        let path = rest.split(['?', '#']).next().unwrap_or("");
        let mut segs = path.split('/').filter(|p| !p.is_empty());
        match (segs.next(), segs.next()) {
            (Some("emotes"), Some(id)) => {
                return SevenTvId::parse(id)
                    .ok()
                    .map(|id| ParsedTarget::Emote(id.as_str().to_owned()));
            }
            (Some("emote-sets"), Some(id)) => {
                if id.eq_ignore_ascii_case("global") {
                    return Some(ParsedTarget::Global);
                }
                return SevenTvId::parse(id)
                    .ok()
                    .map(|id| ParsedTarget::Set(id.as_str().to_owned()));
            }
            _ => return None,
        }
    }
    // A bare 7TV ID is 24-26 alphanumeric chars with at least one digit (avoiding normal words).
    if s.len() >= 24
        && s.bytes().any(|b| b.is_ascii_digit())
        && let Ok(id) = SevenTvId::parse(s)
    {
        return Some(ParsedTarget::AmbiguousId(id.as_str().to_owned()));
    }
    None
}

#[derive(Serialize)]
struct GqlRequest<'a> {
    query: &'static str,
    variables: GqlSearchVars<'a>,
}

#[derive(Serialize)]
struct GqlSearchVars<'a> {
    query: &'a str,
    limit: u32,
    sort: GqlSort,
}

#[derive(Serialize)]
struct GqlSort {
    value: &'static str,
    order: &'static str,
}

#[derive(Deserialize)]
struct GqlResponse {
    data: Option<GqlData>,
}

#[derive(Deserialize)]
struct GqlData {
    emotes: Option<GqlEmoteSearch>,
}

#[derive(Deserialize)]
struct GqlEmoteSearch {
    #[serde(default)]
    items: Vec<ApiEmote>,
}

#[derive(Deserialize)]
struct ApiEmote {
    id: String,
    name: String,
    #[serde(default)]
    animated: bool,
    #[serde(default)]
    host: Option<ApiHost>,
}

#[derive(Deserialize)]
struct ApiHost {
    #[serde(default)]
    files: Vec<ApiFile>,
}

#[derive(Deserialize)]
struct ApiFile {
    name: String,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
}

#[derive(Deserialize)]
struct ApiEmoteSet {
    #[serde(default)]
    name: String,
    #[serde(default)]
    emotes: Vec<ApiSetEntry>,
}

#[derive(Deserialize)]
struct ApiSetEntry {
    id: String,
    name: String,
    #[serde(default)]
    data: Option<ApiEmote>,
}

fn convert_emote(raw: ApiEmote, alias: Option<String>) -> Option<SevenTvEmote> {
    let id = SevenTvId::parse(&raw.id).ok()?;
    let (width, height) = best_dimensions(raw.host.as_ref());
    Some(SevenTvEmote {
        id,
        name: alias.unwrap_or(raw.name),
        width,
        height,
        animated: raw.animated,
    })
}

fn best_dimensions(host: Option<&ApiHost>) -> (u16, u16) {
    let files = match host {
        Some(h) => h.files.as_slice(),
        None => return (64, 64),
    };
    let chosen = files
        .iter()
        .find(|f| f.name == "2x.webp" && f.width > 0 && f.height > 0)
        .or_else(|| {
            files
                .iter()
                .find(|f| f.name == "1x.webp" && f.width > 0 && f.height > 0)
        })
        .or_else(|| files.iter().find(|f| f.width > 0 && f.height > 0));
    match chosen {
        Some(f) => (
            u16::try_from(f.width)
                .unwrap_or(limits::EMOTE_MAX_EDGE)
                .clamp(1, limits::EMOTE_MAX_EDGE),
            u16::try_from(f.height)
                .unwrap_or(limits::EMOTE_MAX_EDGE)
                .clamp(1, limits::EMOTE_MAX_EDGE),
        ),
        None => (64, 64),
    }
}

fn map_reqwest(e: reqwest::Error) -> SevenTvError {
    if e.is_timeout() {
        SevenTvError::Timeout
    } else {
        SevenTvError::Network
    }
}

fn check_status(status: reqwest::StatusCode) -> Result<(), SevenTvError> {
    if status.is_success() {
        Ok(())
    } else if status == reqwest::StatusCode::NOT_FOUND {
        Err(SevenTvError::NotFound)
    } else if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        Err(SevenTvError::RateLimited)
    } else {
        Err(SevenTvError::Unexpected)
    }
}

async fn search_gql(
    http: &reqwest::Client,
    query: &str,
    limit: u32,
) -> Result<Vec<SevenTvEmote>, SevenTvError> {
    let req = GqlRequest {
        query: SEARCH_GQL,
        variables: GqlSearchVars {
            query: query.trim(),
            limit,
            sort: GqlSort {
                value: "popularity",
                order: "DESCENDING",
            },
        },
    };
    let res = http
        .post(SEVENTV_GQL_URL)
        .json(&req)
        .timeout(SEVENTV_TIMEOUT)
        .send()
        .await
        .map_err(map_reqwest)?;
    check_status(res.status())?;
    let body: GqlResponse = res.json().await.map_err(|_| SevenTvError::Unexpected)?;
    let items = body
        .data
        .and_then(|d| d.emotes)
        .map(|e| e.items)
        .ok_or(SevenTvError::Unexpected)?;
    Ok(items
        .into_iter()
        .filter_map(|e| convert_emote(e, None))
        .collect())
}

async fn fetch_emote(http: &reqwest::Client, id: &str) -> Result<SevenTvEmote, SevenTvError> {
    let url = format!("{SEVENTV_EMOTE_URL}/{id}");
    let res = http
        .get(&url)
        .timeout(SEVENTV_TIMEOUT)
        .send()
        .await
        .map_err(map_reqwest)?;
    check_status(res.status())?;
    let raw: ApiEmote = res.json().await.map_err(|_| SevenTvError::Unexpected)?;
    convert_emote(raw, None).ok_or(SevenTvError::Unexpected)
}

async fn fetch_set(http: &reqwest::Client, id: &str) -> Result<SevenTvLookup, SevenTvError> {
    let url = format!("{SEVENTV_SET_URL}/{id}");
    let res = http
        .get(&url)
        .timeout(SEVENTV_TIMEOUT)
        .send()
        .await
        .map_err(map_reqwest)?;
    check_status(res.status())?;
    let raw: ApiEmoteSet = res.json().await.map_err(|_| SevenTvError::Unexpected)?;
    let emotes = raw
        .emotes
        .into_iter()
        .filter_map(|entry| {
            let alias = Some(entry.name);
            match entry.data {
                Some(data) => convert_emote(data, alias),
                None => Some(SevenTvEmote {
                    id: SevenTvId::parse(&entry.id).ok()?,
                    name: alias?,
                    width: 64,
                    height: 64,
                    animated: false,
                }),
            }
        })
        .collect();
    Ok(SevenTvLookup::Set {
        name: if raw.name.is_empty() {
            "7TV Emote Set".to_owned()
        } else {
            raw.name
        },
        emotes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_seventv_links_and_sanitizes_names() {
        assert_eq!(
            parse_target("https://7tv.app/emotes/01F6MQ33FG000FFJ97ZB8MWV52"),
            Some(ParsedTarget::Emote("01F6MQ33FG000FFJ97ZB8MWV52".into()))
        );
        assert_eq!(
            parse_target("7tv.app/emote-sets/01JH0VF0VXCK1WM83GC8WFMCDR?foo=1"),
            Some(ParsedTarget::Set("01JH0VF0VXCK1WM83GC8WFMCDR".into()))
        );
        assert_eq!(parse_target("global"), Some(ParsedTarget::Global));
        assert_eq!(parse_target("peepoHappy"), None);
        assert_eq!(
            sanitize_emote_name("peepo happy!").unwrap().as_str(),
            "peepo_happy"
        );
        assert_eq!(sanitize_emote_name("catJAM").unwrap().as_str(), "catJAM");
        assert!(sanitize_emote_name("!!!").is_none());
    }
}

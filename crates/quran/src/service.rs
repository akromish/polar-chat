use std::fmt;
use std::io::Read;
use std::time::Duration;

use anyhow::{Context, anyhow};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::content::Snapshot;
use crate::{FontName, Keys, WordKey};

const TOKEN_URL: &str = "https://oauth2.quran.foundation/oauth2/token";
const CONTENT_URL: &str = "https://apis.quran.foundation/content";
const FILES_URL: &str = "https://verses.quran.foundation";
const PATHS: &str = "/api/v4/";
const SCOPES: [&str; 2] = ["content", "content.sync.read"];
const STALLED_AFTER: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    NoKeys,
    KeysRefused,
    Offline,
    Withdrawn,
    Failed(String),
}

impl fmt::Display for Problem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Problem::NoKeys => write!(formatter, "There are no keys for quran.com."),
            Problem::KeysRefused => write!(formatter, "quran.com refused these keys."),
            Problem::Offline => write!(formatter, "quran.com could not be reached."),
            Problem::Withdrawn => write!(formatter, "quran.com no longer offers this text."),
            Problem::Failed(reason) => write!(formatter, "{reason}"),
        }
    }
}

impl From<anyhow::Error> for Problem {
    fn from(error: anyhow::Error) -> Self {
        Problem::Failed(format!("{error:#}"))
    }
}

pub struct Service {
    token_url: String,
    content_url: String,
    files_url: String,
    agent: ureq::Agent,
}

pub struct Session {
    token: String,
    client_id: String,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
}

#[derive(Deserialize)]
struct Answer {
    sync: Page,
}

#[derive(Deserialize)]
struct Page {
    has_more: bool,
    next_page_url: Option<String>,
    next_sync_token: Option<String>,
    mutations: Vec<Mutation>,
}

#[derive(Debug, Deserialize)]
pub struct Mutation {
    pub sequence: u64,
    #[serde(rename = "type")]
    pub kind: String,
    pub resource_group: String,
}

pub struct Changes {
    pub mutations: Vec<Mutation>,
    pub sync_token: String,
}

enum Refusal {
    Status(u16),
    Problem(Problem),
}

impl From<Refusal> for Problem {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Status(401 | 403) => Problem::KeysRefused,
            Refusal::Status(status) => {
                Problem::Failed(format!("quran.com answered with an error ({status})."))
            }
            Refusal::Problem(problem) => problem,
        }
    }
}

impl From<ureq::Error> for Refusal {
    fn from(error: ureq::Error) -> Self {
        match error {
            ureq::Error::StatusCode(status) => Refusal::Status(status),
            _ => Refusal::Problem(Problem::Offline),
        }
    }
}

impl Default for Service {
    fn default() -> Self {
        Self::at(TOKEN_URL, CONTENT_URL, FILES_URL)
    }
}

impl Service {
    pub fn at(token_url: &str, content_url: &str, files_url: &str) -> Self {
        Self {
            token_url: token_url.into(),
            content_url: content_url.into(),
            files_url: files_url.into(),
            agent: ureq::Agent::config_builder()
                .timeout_connect(Some(STALLED_AFTER))
                .timeout_per_read(Some(STALLED_AFTER))
                .build()
                .into(),
        }
    }

    pub fn sign_in(&self, keys: &Keys) -> Result<Session, Problem> {
        let mut refused = Problem::KeysRefused;
        for scope in SCOPES {
            match self.token(keys, scope) {
                Ok(token) => {
                    return Ok(Session {
                        token,
                        client_id: keys.client_id().into(),
                    });
                }
                Err(Refusal::Status(400)) => refused = Refusal::Status(400).into(),
                Err(refusal) => return Err(refusal.into()),
            }
        }
        Err(refused)
    }

    fn token(&self, keys: &Keys, scope: &str) -> Result<String, Refusal> {
        let pair = format!("{}:{}", keys.client_id(), keys.secret());
        let response = self
            .agent
            .post(&self.token_url)
            .header(
                "authorization",
                format!("Basic {}", BASE64_STANDARD.encode(pair)),
            )
            .send_form([("grant_type", "client_credentials"), ("scope", scope)])?;
        Ok(json::<Token>(response)?.access_token)
    }

    pub fn changes(
        &self,
        session: &Session,
        resources: &str,
        since: Option<&str>,
    ) -> Result<Changes, Problem> {
        match self.changes_since(session, resources, since) {
            Err(Refusal::Status(400 | 404 | 409 | 410 | 422)) if since.is_some() => {
                self.changes_since(session, resources, None)
            }
            changes => changes,
        }
        .map_err(Problem::from)
    }

    fn changes_since(
        &self,
        session: &Session,
        resources: &str,
        since: Option<&str>,
    ) -> Result<Changes, Refusal> {
        let start = match since {
            Some(token) => ("sync_token", token),
            None => ("bootstrap", "true"),
        };
        let mut request = self
            .content(session, "/api/v4/resources/sync")?
            .query(start.0, start.1)
            .query("resources", resources)
            .query("per_page", "100");
        let mut mutations = Vec::new();
        loop {
            let page = json::<Answer>(request.call()?)?.sync;
            mutations.extend(page.mutations);
            match (page.has_more, page.next_page_url, page.next_sync_token) {
                (true, Some(next), _) => request = self.content(session, &next)?,
                (false, _, Some(sync_token)) => {
                    return Ok(Changes {
                        mutations,
                        sync_token,
                    });
                }
                _ => {
                    let reason = "quran.com's list of changes was cut off.".into();
                    return Err(Refusal::Problem(Problem::Failed(reason)));
                }
            }
        }
    }

    pub fn snapshot<Record: DeserializeOwned>(
        &self,
        session: &Session,
        resource: &str,
    ) -> Result<Snapshot<Record>, Problem> {
        let path = format!("/api/v4/resources/snapshots/{resource}");
        let response = self
            .content(session, &path)?
            .call()
            .map_err(Refusal::from)?;
        Ok(json(response)?)
    }

    fn content(
        &self,
        session: &Session,
        path: &str,
    ) -> Result<ureq::RequestBuilder<ureq::typestate::WithoutBody>, Refusal> {
        if !path.starts_with(PATHS) {
            let reason = "quran.com sent an address the app does not follow.".into();
            return Err(Refusal::Problem(Problem::Failed(reason)));
        }
        Ok(self
            .agent
            .get(format!("{}{path}", self.content_url))
            .header("x-auth-token", &session.token)
            .header("x-client-id", &session.client_id))
    }

    pub fn font(&self, name: FontName) -> Result<Vec<u8>, Problem> {
        let path = match name {
            FontName::SurahNames => "fonts/quran/surah-names/v1/sura_names.ttf".into(),
            FontName::Page(page) => format!("fonts/quran/hafs/v4/colrv1/ttf/p{page}.ttf"),
        };
        self.file(&path)
    }

    pub fn recording(&self, WordKey { verse, word }: WordKey) -> Result<Vec<u8>, Problem> {
        let (surah, verse) = (verse.surah, verse.verse);
        let recording = self.file(&format!("wbw/{surah:03}_{verse:03}_{word:03}.mp3"))?;
        let is_mp3 = recording.starts_with(b"ID3") || recording.starts_with(&[0xff]);
        match is_mp3 {
            true => Ok(recording),
            false => Err(Problem::Failed(
                "quran.com sent something that is not a recording.".into(),
            )),
        }
    }

    fn file(&self, path: &str) -> Result<Vec<u8>, Problem> {
        let response = self.agent.get(format!("{}/{path}", self.files_url)).call();
        Ok(whole(response.map_err(Refusal::from)?)?)
    }
}

fn whole(response: ureq::http::Response<ureq::Body>) -> Result<Vec<u8>, Refusal> {
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .read_to_end(&mut bytes)
        .map_err(|_| Refusal::Problem(Problem::Offline))?;
    Ok(bytes)
}

fn json<T: DeserializeOwned>(response: ureq::http::Response<ureq::Body>) -> Result<T, Refusal> {
    serde_json::from_slice(&whole(response)?)
        .map_err(|error| anyhow!(error))
        .context("quran.com's answer could not be read")
        .map_err(|error| Refusal::Problem(error.into()))
}

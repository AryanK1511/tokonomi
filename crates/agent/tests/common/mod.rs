#![allow(
    dead_code,
    unreachable_pub,
    reason = "shared by several oracle binaries that each use a subset"
)]

use std::sync::{Arc, Mutex};

use tokonomi_agent::auth::{Credentials, HubClient, HubResponse, HubTransport};

pub const POLICY_ALL: &str = r#"{"collection_policy":{"traces":true,"tools":["claude_code","codex","antigravity"],"exclude_projects":[],"exclude_trace_projects":[],"redaction":{"enabled":true,"extra_patterns":["FOO_[0-9]+"]}}}"#;
pub const POLICY_NO_TRACES: &str = r#"{"collection_policy":{"traces":false,"tools":["claude_code","codex","antigravity"],"exclude_projects":[],"exclude_trace_projects":[],"redaction":{"enabled":true,"extra_patterns":[]}}}"#;
pub const POLICY_CLAUDE_ONLY: &str = r#"{"collection_policy":{"traces":true,"tools":["claude_code"],"exclude_projects":[],"exclude_trace_projects":[],"redaction":{"enabled":true,"extra_patterns":[]}}}"#;

#[derive(Clone, Debug, Default)]
pub struct Request {
    pub url: String,
    pub bearer: Option<String>,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

type Replies = Arc<Mutex<Vec<Result<(u16, String), String>>>>;

#[derive(Clone, Default)]
pub struct Recorder {
    replies: Replies,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl Recorder {
    pub fn new(replies: Vec<Result<(u16, &str), &str>>) -> Self {
        Self {
            replies: Arc::new(Mutex::new(
                replies
                    .into_iter()
                    .map(|r| r.map(|(s, b)| (s, b.to_owned())).map_err(str::to_owned))
                    .collect(),
            )),
            requests: Arc::default(),
        }
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().map(|r| r.clone()).unwrap_or_default()
    }

    fn reply(&self, request: Request) -> Result<HubResponse, String> {
        if let Ok(mut log) = self.requests.lock() {
            log.push(request);
        }
        let mut replies = self.replies.lock().map_err(|e| e.to_string())?;
        let next = if replies.is_empty() {
            Ok((200, "{}".to_owned()))
        } else {
            replies.remove(0)
        };
        next.map(|(status, body)| HubResponse { status, body })
    }
}

impl HubTransport for Recorder {
    fn post(
        &self,
        url: &str,
        bearer: Option<&str>,
        json_body: &str,
    ) -> Result<HubResponse, String> {
        self.reply(Request {
            url: url.to_owned(),
            bearer: bearer.map(str::to_owned),
            body: json_body.as_bytes().to_vec(),
            headers: Vec::new(),
        })
    }

    fn post_bytes(
        &self,
        url: &str,
        bearer: Option<&str>,
        headers: &[(&str, String)],
        body: &[u8],
    ) -> Result<HubResponse, String> {
        self.reply(Request {
            url: url.to_owned(),
            bearer: bearer.map(str::to_owned),
            body: body.to_vec(),
            headers: headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect(),
        })
    }
}

pub fn client(recorder: &Recorder) -> Result<HubClient, Box<dyn std::error::Error>> {
    let creds = Credentials {
        hub_url: "https://hub.example.com".to_owned(),
        machine_id: "m_1".to_owned(),
        machine_secret: "tks_secret".to_owned(),
    };
    Ok(HubClient::new(creds, Box::new(recorder.clone()), false)?)
}

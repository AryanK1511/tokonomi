use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceTitle {
    pub text: String,
    pub custom: bool,
}

impl TraceTitle {
    pub fn new(text: &str, custom: bool) -> Option<Self> {
        let text: String = text
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        let text = text.trim();
        (!text.is_empty()).then(|| Self {
            text: text.to_owned(),
            custom,
        })
    }

    pub fn header(&self) -> String {
        let flag = if self.custom { "1" } else { "0" };
        format!("{flag}.{}", URL_SAFE_NO_PAD.encode(&self.text))
    }

    pub fn from_header(value: &str) -> Option<Self> {
        if value.len() > 1100 {
            return None;
        }
        let (flag, encoded) = value.split_once('.')?;
        let text = String::from_utf8(URL_SAFE_NO_PAD.decode(encoded).ok()?).ok()?;
        Self::new(&text, flag == "1")
    }

    pub fn from_claude(raw: &[u8], session: &str) -> Option<Self> {
        let mut state = ClaudeTitles::default();
        state.apply(raw, session);
        state.current()
    }
}

#[derive(Default)]
pub struct ClaudeTitles {
    pub manual: Option<String>,
    pub generated: Option<String>,
}
impl std::fmt::Debug for ClaudeTitles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClaudeTitles").finish_non_exhaustive()
    }
}

impl ClaudeTitles {
    pub fn current(&self) -> Option<TraceTitle> {
        self.manual
            .as_ref()
            .or(self.generated.as_ref())
            .map(|text| TraceTitle {
                text: text.clone(),
                custom: self.manual.is_some(),
            })
    }

    pub fn apply(&mut self, raw: &[u8], session: &str) -> bool {
        let mut found = false;
        for line in raw.split(|b| *b == b'\n') {
            if !line.windows(7).any(|s| s == b"-title\"") {
                continue;
            }
            let Ok(row) = serde_json::from_slice::<serde_json::Value>(line) else {
                continue;
            };
            if row["sessionId"].as_str() != Some(session) {
                continue;
            }
            let (field, slot) = match row["type"].as_str() {
                Some("custom-title") => ("customTitle", &mut self.manual),
                Some("ai-title") => ("aiTitle", &mut self.generated),
                _ => continue,
            };
            if let Some(text) = row[field].as_str() {
                if text.is_empty() {
                    *slot = None
                } else if let Some(name) = TraceTitle::new(text, false) {
                    *slot = Some(name.text)
                } else {
                    continue;
                }
                found = true;
            }
        }
        found
    }
}

// Missing title is malformed. Only an explicit JSON null clears a name.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TitleUpdate {
    pub tool: crate::model::Tool,
    pub session_id: String,
    pub source_hash: String,
    pub seq: i64,
    pub sha256: String,
    pub revision: i64,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub title: Option<String>,
    #[serde(default)]
    pub custom: bool,
}
impl std::fmt::Debug for TitleUpdate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TitleUpdate").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: R-LFT-11 R-SYNC-1
    #[test]
    fn explicit_titles_only_for_the_matching_session() {
        let raw = br#"{"type":"user","sessionId":"s","message":"secret"}
{"type":"custom-title","sessionId":"other","customTitle":"wrong"}"#;
        assert_eq!(TraceTitle::from_claude(raw, "s"), None);
        let raw = br#"{"type":"custom-title","sessionId":"s","customTitle":"Fix \u2603"}
{"type":"ai-title","sessionId":"s","aiTitle":"generated"}"#;
        let title = TraceTitle::from_claude(raw, "s").unwrap();
        assert_eq!(title.text, "Fix ☃");
        assert_eq!(TraceTitle::from_header(&title.header()), Some(title));
    }
}

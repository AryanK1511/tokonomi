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
        (!text.is_empty()).then_some(Self { text, custom })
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
        let mut result: Option<Self> = None;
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
            let (field, custom) = match row["type"].as_str() {
                Some("custom-title") => ("customTitle", true),
                Some("ai-title") if !result.as_ref().is_some_and(|t| t.custom) => {
                    ("aiTitle", false)
                }
                _ => continue,
            };
            if let Some(title) = row[field].as_str().and_then(|s| Self::new(s, custom)) {
                result = Some(title);
            }
        }
        result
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

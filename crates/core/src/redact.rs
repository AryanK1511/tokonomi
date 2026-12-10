const SECRET_PREFIXES: [&str; 2] = ["tkj_", "tks_"];
const REDACTED: &str = "[REDACTED]";

fn is_base64url(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_'
}

pub fn redact_secrets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = SECRET_PREFIXES.iter().filter_map(|p| rest.find(p)).min() {
        let body_start = start + 4;
        let body_len = rest.as_bytes()[body_start..]
            .iter()
            .take_while(|b| is_base64url(b))
            .count();
        if body_len == 0 {
            out.push_str(&rest[..body_start]);
        } else {
            out.push_str(&rest[..start]);
            out.push_str(REDACTED);
        }
        rest = &rest[body_start + body_len..];
    }
    out.push_str(rest);
    out
}

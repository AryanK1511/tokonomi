use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

const MACHINE_ID_PREFIX: &str = "m_";
const MACHINE_ID_BYTES: usize = 16;

pub fn random_base64url(len: usize) -> Result<String, getrandom::Error> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf)?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

pub fn new_machine_id() -> Result<String, getrandom::Error> {
    Ok(format!(
        "{MACHINE_ID_PREFIX}{}",
        random_base64url(MACHINE_ID_BYTES)?
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_id_is_prefix_plus_22_base64url_chars() {
        let id = new_machine_id().unwrap();
        let body = id.strip_prefix("m_").unwrap();
        assert_eq!(body.len(), 22);
        assert!(
            body.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        assert_ne!(id, new_machine_id().unwrap());
    }
}

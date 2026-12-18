use std::sync::Mutex;

use tempfile::TempDir;
use tokonomi_client::{
    ActivityFilter, HttpResponse, HubQueryClient, QueryClientError, QueryTransport,
    load_query_credentials, same_hub_origin, save_query_credentials,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

struct RecordingTransport {
    calls: Mutex<Vec<(String, String)>>,
    response: Result<HttpResponse, fn() -> QueryClientError>,
}

impl QueryTransport for RecordingTransport {
    fn get(&self, url: &str, bearer: &str) -> Result<HttpResponse, QueryClientError> {
        if let Ok(mut calls) = self.calls.lock() {
            calls.push((url.to_owned(), bearer.to_owned()));
        }
        match &self.response {
            Ok(resp) => Ok(resp.clone()),
            Err(mk) => Err(mk()),
        }
    }
}

// Covers: R-QRY-5
#[test]
fn credentials_enforce_permissions_transport_redaction_and_origin_matching() -> TestResult {
    let dir = TempDir::new()?;
    let creds_path = dir.path().join("query-credentials.json");
    let token = format!("tkq_{}", "A".repeat(43));

    // Non-loopback HTTP is rejected before saving or sending.
    let err = save_query_credentials(&creds_path, "http://hub.example.com", &token, false);
    assert!(matches!(err, Err(QueryClientError::InsecureTransport(_))));
    assert!(!creds_path.exists());

    let saved = save_query_credentials(&creds_path, "https://Hub.Example.com:443/", &token, false)?;
    assert_eq!(saved.hub_url, "https://Hub.Example.com:443");
    assert!(!format!("{saved:?}").contains(&token));

    let loaded = load_query_credentials(&creds_path)?.ok_or("missing stored creds")?;
    assert_eq!(loaded, saved);
    assert!(same_hub_origin(&loaded.hub_url, "https://hub.example.com")?);
    assert!(!same_hub_origin(
        &loaded.hub_url,
        "https://evil.example.com"
    )?);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&creds_path)?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        std::fs::set_permissions(&creds_path, std::fs::Permissions::from_mode(0o644))?;
        let err = load_query_credentials(&creds_path);
        assert!(matches!(err, Err(QueryClientError::InsecurePermissions(_))));
    }

    // Client constructor rejects non-loopback HTTP before any request is sent.
    let transport = RecordingTransport {
        calls: Mutex::new(Vec::new()),
        response: Ok(HttpResponse {
            status: 200,
            body: "{}".to_owned(),
        }),
    };
    let err = HubQueryClient::with_transport("http://remote.example.com", &token, false, transport);
    assert!(matches!(err, Err(QueryClientError::InsecureTransport(_))));
    Ok(())
}

// Covers: R-QRY-5
#[test]
fn client_distinguishes_http_and_transport_error_classes_and_redacts_token() -> TestResult {
    let token = format!("tkq_{}", "B".repeat(43));

    let check_status =
        |status: u16, body: &str| -> Result<QueryClientError, Box<dyn std::error::Error>> {
            let client = HubQueryClient::with_transport(
                "http://127.0.0.1:4193",
                &token,
                false,
                RecordingTransport {
                    calls: Mutex::new(Vec::new()),
                    response: Ok(HttpResponse {
                        status,
                        body: body.to_owned(),
                    }),
                },
            )?;
            assert!(!format!("{client:?}").contains(&token));
            match client.overview(&ActivityFilter::default()) {
                Err(err) => Ok(err),
                Ok(_) => Err("expected error".into()),
            }
        };

    assert!(matches!(
        check_status(400, r#"{"error":"invalid range"}"#)?,
        QueryClientError::InvalidInput(msg) if msg.contains("invalid range")
    ));
    assert!(matches!(
        check_status(401, "")?,
        QueryClientError::Unauthorized(_)
    ));
    assert!(matches!(
        check_status(403, r#"{"error":"trace access denied"}"#)?,
        QueryClientError::Forbidden(msg) if msg.contains("trace access denied")
    ));
    assert!(matches!(
        check_status(404, r#"{"error":"not found"}"#)?,
        QueryClientError::NotFound(_)
    ));
    assert!(matches!(
        check_status(503, "down")?,
        QueryClientError::ServerError { status: 503, .. }
    ));

    let unreachable = HubQueryClient::with_transport(
        "http://127.0.0.1:4193",
        &token,
        false,
        RecordingTransport {
            calls: Mutex::new(Vec::new()),
            response: Err(|| QueryClientError::Unreachable("connection refused".to_owned())),
        },
    )?;
    assert!(matches!(
        unreachable.progress(),
        Err(QueryClientError::Unreachable(_))
    ));
    Ok(())
}

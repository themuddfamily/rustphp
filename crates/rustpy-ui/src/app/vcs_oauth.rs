//! User initiated GitHub device authorization. Tokens stay in memory and only reach GitHub HTTPS.
use std::{
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};
pub(super) enum Event {
    Code { uri: String, code: String },
    Token(String),
    Error(String),
}
pub(super) fn start(client: String) -> Receiver<Event> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(20))
            .build();
        let json = |response: ureq::Response| -> Result<serde_json::Value, String> {
            let text = response.into_string().map_err(|e| e.to_string())?;
            serde_json::from_str(&text).map_err(|e| e.to_string())
        };
        let result = (|| -> Result<(), String> {
            let response = agent
                .post("https://github.com/login/device/code")
                .set("Accept", "application/json")
                .send_form(&[("client_id", client.as_str()), ("scope", "repo")])
                .map_err(|e| e.to_string())?;
            let data = json(response)?;
            let required = |name: &str| {
                data[name]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("Missing {name} in device authorization response"))
            };
            let device = required("device_code")?;
            let uri = required("verification_uri")?;
            if !uri.starts_with("https://github.com/") {
                return Err("Unexpected authorization origin".into());
            }
            tx.send(Event::Code {
                uri,
                code: required("user_code")?,
            })
            .map_err(|e| e.to_string())?;
            let expires = Duration::from_secs(data["expires_in"].as_u64().unwrap_or(900).min(1800));
            let mut interval = data["interval"].as_u64().unwrap_or(5).max(5);
            let start = Instant::now();
            while start.elapsed() < expires {
                std::thread::sleep(Duration::from_secs(interval));
                let response = agent
                    .post("https://github.com/login/oauth/access_token")
                    .set("Accept", "application/json")
                    .send_form(&[
                        ("client_id", client.as_str()),
                        ("device_code", device.as_str()),
                        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ])
                    .map_err(|e| e.to_string())?;
                let data = json(response)?;
                if let Some(token) = data["access_token"].as_str() {
                    tx.send(Event::Token(token.into()))
                        .map_err(|e| e.to_string())?;
                    return Ok(());
                }
                match data["error"].as_str() {
                    Some("authorization_pending") => {}
                    Some("slow_down") => interval += 5,
                    Some(error) => return Err(format!("GitHub authorization: {error}")),
                    None => return Err("GitHub returned an invalid token response".into()),
                }
            }
            Err("GitHub authorization expired".into())
        })();
        if let Err(error) = result {
            let _ = tx.send(Event::Error(error));
        }
    });
    rx
}
pub(super) fn authorization(token: &str) -> String {
    use base64::Engine;
    format!(
        "AUTHORIZATION: basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{token}"))
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn token_becomes_a_git_https_basic_header() {
        use base64::Engine;
        let header = super::authorization("fixture-token");
        let encoded = header.strip_prefix("AUTHORIZATION: basic ").unwrap();
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .unwrap(),
            b"x-access-token:fixture-token"
        );
    }
}

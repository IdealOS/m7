//! Google's sign-in for an installed app, the parts with no I/O: the consent
//! page's address, what the browser brings back to the loopback port, and the
//! token answer. `osctl mail login` (on a computer with a browser) and maild's
//! `login` (on the device, through the Web app) both use them.
//!
//! The flow: make a PKCE verifier and a state, listen on `http://127.0.0.1:PORT`,
//! open [`auth_url`] in a browser, read the code from the request the browser
//! makes to the port when the user has said yes ([`redirect_code`]), and trade
//! it for a refresh token at [`TOKEN_URL`] with [`token_form`]
//! ([`refresh_token`]). The code is no use without the verifier, which never
//! leaves this device.

use serde_json::Value;

use crate::sha256::Sha256;

pub const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

/// The scopes maild asks for: Gmail's read, label, archive, trash and send (not
/// delete for good), the contacts, read and write, and the calendars.
pub const SCOPE: &str = "https://www.googleapis.com/auth/gmail.modify https://www.googleapis.com/auth/contacts \
                         https://www.googleapis.com/auth/calendar";

/// The client id and secret in Google's client file (`{"installed": {...}}`),
/// the JSON Google Cloud gives for an OAuth client of type "Desktop app".
pub fn client_from(json: &str) -> Result<(String, String), String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("the client file isn't JSON: {e}"))?;
    let c = v.get("installed").or_else(|| v.get("web")).unwrap_or(&v);
    let get = |k: &str| c.get(k).and_then(Value::as_str).map(str::to_owned);
    match (get("client_id"), get("client_secret")) {
        (Some(id), Some(secret)) => Ok((id, secret)),
        _ => Err("the client file has no client_id and client_secret".into()),
    }
}

/// `text` for a URL: everything but letters, digits and `-._~` as `%XX`.
pub fn enc(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A URL query value decoded: `%XX` and `+`.
pub fn dec(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Base64, URL-safe, without padding.
pub fn b64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// PKCE's challenge for `verifier`: its SHA-256, in URL-safe base64.
pub fn challenge(verifier: &str) -> String {
    let mut h = Sha256::default();
    h.update(verifier.as_bytes());
    b64url(&h.digest())
}

/// `n` random bytes, from the kernel.
pub fn random(n: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut bytes = vec![0; n];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| format!("no randomness: {e}"))?;
    Ok(bytes)
}

/// Google's consent page for `client_id`, answering to `redirect`.
pub fn auth_url(client_id: &str, redirect: &str, verifier: &str, state: &str) -> String {
    let params = [
        ("client_id", client_id),
        ("redirect_uri", redirect),
        ("response_type", "code"),
        ("scope", SCOPE),
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("code_challenge", &challenge(verifier)),
        ("code_challenge_method", "S256"),
        ("state", state),
    ];
    let query: Vec<String> = params.iter().map(|(k, v)| format!("{k}={}", enc(v))).collect();
    format!("{AUTH_URL}?{}", query.join("&"))
}

/// What a request to the loopback port says: `Ok(Some(code))` for Google's
/// answer with `state`, `Ok(None)` for anything else (the browser asking for an
/// icon), `Err` for a refusal or the wrong state.
pub fn redirect_code(request_line: &str, state: &str) -> Result<Option<String>, String> {
    let target = request_line.split_whitespace().nth(1).unwrap_or("");
    let Some((path, query)) = target.split_once('?') else { return Ok(None) };
    if path != "/" {
        return Ok(None);
    }
    let get = |key: &str| {
        query.split('&').find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| dec(v)))
    };
    if let Some(e) = get("error") {
        return Err(format!("Google said no: {e}"));
    }
    if get("state").as_deref() != Some(state) {
        return Err("the answer isn't to this sign-in (its state differs)".into());
    }
    get("code").map(Some).ok_or_else(|| "Google's answer has no code".into())
}

/// The form that trades `code` for tokens at [`TOKEN_URL`].
pub fn token_form<'a>(
    code: &'a str,
    client_id: &'a str,
    client_secret: &'a str,
    redirect: &'a str,
    verifier: &'a str,
) -> [(&'static str, &'a str); 6] {
    [
        ("code", code),
        ("client_id", client_id),
        ("client_secret", client_secret),
        ("redirect_uri", redirect),
        ("grant_type", "authorization_code"),
        ("code_verifier", verifier),
    ]
}

/// The refresh token in Google's answer to [`token_form`] (HTTP `status`, `body`).
pub fn refresh_token(status: u16, body: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if status != 200 {
        let why = v
            .get("error_description")
            .or(v.get("error"))
            .and_then(Value::as_str)
            .unwrap_or("no reason given");
        return Err(format!("Google wouldn't give a token ({status}): {why}"));
    }
    v.get("refresh_token").and_then(Value::as_str).map(str::to_owned).ok_or_else(|| {
        "Google gave no refresh token. Remove the app at myaccount.google.com/permissions and sign in again".into()
    })
}

/// The page the browser shows after it brings the answer back.
pub fn answer_page(text: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n\
         <!doctype html><title>idealos</title><p style=\"font: 16px sans-serif\">{text}</p>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_client_file_and_googles_answers_are_read() {
        let file = r#"{"installed": {"client_id": "123.apps.googleusercontent.com", "client_secret": "GOCSPX-x",
                       "redirect_uris": ["http://localhost"]}}"#;
        assert_eq!(client_from(file), Ok(("123.apps.googleusercontent.com".into(), "GOCSPX-x".into())));
        assert!(client_from(r#"{"installed": {}}"#).is_err());

        let line = |q: &str| format!("GET /?{q} HTTP/1.1");
        assert_eq!(redirect_code(&line("state=s1&code=4%2F0Ab&scope=x"), "s1"), Ok(Some("4/0Ab".into())));
        assert_eq!(redirect_code("GET /favicon.ico HTTP/1.1", "s1"), Ok(None));
        assert!(redirect_code(&line("state=other&code=c"), "s1").unwrap_err().contains("state"));
        assert_eq!(
            redirect_code(&line("error=access_denied&state=s1"), "s1"),
            Err("Google said no: access_denied".into())
        );

        assert_eq!(
            refresh_token(200, r#"{"refresh_token": "1//r", "access_token": "a"}"#),
            Ok("1//r".into())
        );
        assert!(refresh_token(200, r#"{"access_token": "a"}"#).unwrap_err().contains("no refresh token"));
        assert_eq!(
            refresh_token(400, r#"{"error": "invalid_grant", "error_description": "Bad Request"}"#),
            Err("Google wouldn't give a token (400): Bad Request".into())
        );
    }

    #[test]
    fn the_consent_page_asks_with_pkce() {
        // RFC 7636's example: this verifier's S256 challenge.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let url = auth_url("cid", "http://127.0.0.1:5000", "v", "st");
        assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?client_id=cid&redirect_uri=http%3A%2F%2F127.0.0.1%3A5000&"), "{url}");
        assert!(url.contains("scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fgmail.modify"));
        assert!(
            url.contains("&access_type=offline&prompt=consent&")
                && url.contains("&code_challenge_method=S256&state=st")
        );
        assert_eq!(dec("a%20b+c%2"), "a b c%2");
        assert_eq!(random(16).unwrap().len(), 16);
    }
}

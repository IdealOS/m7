//! Signing in to Google on the device: `login`.
//!
//! The same flow as `osctl mail login` on a computer with a browser (see
//! `protocol::google_oauth`), with the Web app as the browser: listen on a
//! loopback port, have Google's consent page opened, wait for the browser to
//! bring Google's answer back to the port, and trade the code for a refresh
//! token. The browser is shown a short page saying how it went.

use std::time::Duration;

use protocol::google_oauth::{
    answer_page, auth_url, b64url, random, redirect_code, refresh_token, token_form,
};
use protocol::mail::ConnectParams;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

/// Why a sign-in didn't end with tokens.
#[derive(Debug, PartialEq)]
pub enum Failed {
    /// Google said no, or the answer was wrong.
    Rejected(String),
    /// Google couldn't be reached, or the page couldn't be opened.
    Unreachable(String),
    /// No answer in time, or another sign-in started.
    Abandoned(String),
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Failed::Rejected(e) | Failed::Unreachable(e) | Failed::Abandoned(e) => f.write_str(e),
        }
    }
}

/// How long the browser has to send its request once it has connected.
const REQUEST_WAIT: Duration = Duration::from_secs(10);

/// Sign in with the OAuth client `client_id` and `client_secret`: listen on a
/// loopback port, `open` Google's consent page, and wait (up to `wait`, or
/// until `cancel`) for the answer, then trade it at `token_url`.
pub async fn sign_in<F, Fut>(
    client_id: String,
    client_secret: String,
    token_url: &str,
    wait: Duration,
    open: F,
    cancel: oneshot::Receiver<()>,
) -> Result<ConnectParams, Failed>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
{
    let verifier = b64url(&random(48).map_err(Failed::Unreachable)?);
    let state = b64url(&random(16).map_err(Failed::Unreachable)?);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| Failed::Unreachable(format!("no loopback port: {e}")))?;
    let port = listener.local_addr().map_err(|e| Failed::Unreachable(e.to_string()))?.port();
    let redirect = format!("http://127.0.0.1:{port}");
    open(auth_url(&client_id, &redirect, &verifier, &state))
        .await
        .map_err(|e| Failed::Unreachable(format!("couldn't open Google's sign-in: {e}")))?;
    log::info!("maild: waiting for Google's sign-in on port {port}");

    let answer = async {
        loop {
            let Ok((stream, _)) = listener.accept().await else { continue };
            let (read, mut write) = stream.into_split();
            let mut line = String::new();
            let mut reader = BufReader::new(read);
            if tokio::time::timeout(REQUEST_WAIT, reader.read_line(&mut line)).await.is_err() {
                continue;
            }
            let result = match redirect_code(&line, &state) {
                Ok(None) => {
                    // The browser asking for an icon, say.
                    let _ = write.write_all(answer_page("").as_bytes()).await;
                    continue;
                }
                Ok(Some(code)) => {
                    trade(token_url, code, &client_id, &client_secret, &redirect, &verifier).await
                }
                Err(e) => Err(Failed::Rejected(e)),
            };
            let page = match &result {
                Ok(_) => "Signed in to Gmail. You can close this window.",
                Err(_) => "Signing in to Gmail didn't work. Settings says why.",
            };
            let _ = write.write_all(answer_page(page).as_bytes()).await;
            let _ = write.shutdown().await;
            return result;
        }
    };
    let refresh_token = tokio::select! {
        r = answer => r?,
        _ = tokio::time::sleep(wait) => {
            return Err(Failed::Abandoned("no answer from Google's sign-in in time".into()));
        }
        _ = cancel => return Err(Failed::Abandoned("another sign-in started".into())),
    };
    Ok(ConnectParams { client_id, client_secret, refresh_token })
}

/// Trade `code` for a refresh token at `token_url`.
async fn trade(
    token_url: &str,
    code: String,
    client_id: &str,
    client_secret: &str,
    redirect: &str,
    verifier: &str,
) -> Result<String, Failed> {
    let (url, id, secret, redirect, verifier) = (
        token_url.to_owned(),
        client_id.to_owned(),
        client_secret.to_owned(),
        redirect.to_owned(),
        verifier.to_owned(),
    );
    tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .into();
        let form = token_form(&code, &id, &secret, &redirect, &verifier);
        let mut resp = agent
            .post(&url)
            .send_form(form)
            .map_err(|e| Failed::Unreachable(format!("can't reach Google: {e}")))?;
        let status = resp.status().as_u16();
        let body = resp.body_mut().read_to_string().map_err(|e| Failed::Unreachable(e.to_string()))?;
        refresh_token(status, &body).map_err(Failed::Rejected)
    })
    .await
    .map_err(|e| Failed::Unreachable(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, Read, Write};

    use super::*;

    /// A pretend Google token endpoint answering once with `status` and `body`;
    /// its address, and the form it was sent.
    fn token_server(status: u16, body: &'static str) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/token", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                let h = h.trim_end().to_ascii_lowercase();
                if h.is_empty() {
                    break;
                }
                if let Some(v) = h.strip_prefix("content-length: ") {
                    length = v.parse().unwrap();
                }
            }
            let mut form = vec![0; length];
            reader.read_exact(&mut form).unwrap();
            tx.send(String::from_utf8(form).unwrap()).unwrap();
            let mut out = stream;
            write!(
                out,
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        (url, rx)
    }

    /// The query value `key` in `url`.
    fn param(url: &str, key: &str) -> String {
        let query = url.split_once('?').unwrap().1;
        let v = query.split('&').find_map(|kv| kv.strip_prefix(&format!("{key}="))).unwrap();
        protocol::google_oauth::dec(v)
    }

    /// Play the browser: once the page is "opened", send `query` (with `{state}`
    /// filled in) to the redirect address; what the browser was shown.
    async fn browse(opened: oneshot::Receiver<String>, query: &'static str) -> String {
        let url = opened.await.unwrap();
        let redirect = param(&url, "redirect_uri");
        let target = format!("{redirect}/?{}", query.replace("{state}", &param(&url, "state")));
        tokio::task::spawn_blocking(move || {
            let addr = target.trim_start_matches("http://").split('/').next().unwrap().to_owned();
            let mut s = std::net::TcpStream::connect(addr).unwrap();
            let path = &target[target.find("/?").unwrap()..];
            write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
            let mut page = String::new();
            s.read_to_string(&mut page).unwrap();
            page
        })
        .await
        .unwrap()
    }

    async fn run(token_url: &str, query: &'static str) -> (Result<ConnectParams, Failed>, String) {
        let (tx, opened) = oneshot::channel();
        let (_keep, cancel) = oneshot::channel();
        let open = |url: String| async move {
            tx.send(url).unwrap();
            Ok(())
        };
        let (result, page) = tokio::join!(
            sign_in("cid".into(), "secret".into(), token_url, Duration::from_secs(5), open, cancel),
            browse(opened, query)
        );
        (result, page)
    }

    #[tokio::test]
    async fn the_browsers_answer_is_traded_for_a_refresh_token() {
        let (token_url, form) = token_server(200, r#"{"access_token": "a", "refresh_token": "1//r"}"#);
        let (result, page) = run(&token_url, "state={state}&code=4%2F0Ab&scope=x").await;
        let tokens = result.unwrap();
        assert_eq!((tokens.client_id.as_str(), tokens.refresh_token.as_str()), ("cid", "1//r"));
        assert!(page.contains("Signed in to Gmail"), "{page}");
        let form = form.recv().unwrap();
        assert!(form.contains("code=4%2F0Ab") && form.contains("grant_type=authorization_code"), "{form}");
        assert!(
            form.contains("code_verifier=") && form.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A"),
            "{form}"
        );
    }

    #[tokio::test]
    async fn a_refusal_or_a_wrong_state_fails_without_asking_google() {
        let (result, page) = run("http://127.0.0.1:9/never", "error=access_denied&state={state}").await;
        assert_eq!(result.unwrap_err(), Failed::Rejected("Google said no: access_denied".into()));
        assert!(page.contains("didn't work"), "{page}");
        let (result, _) = run("http://127.0.0.1:9/never", "state=someone-else&code=c").await;
        assert!(matches!(result, Err(Failed::Rejected(e)) if e.contains("state")));
    }

    #[tokio::test]
    async fn it_gives_up_when_told_or_when_the_page_wont_open() {
        let (stop, cancel) = oneshot::channel();
        stop.send(()).unwrap();
        let r =
            sign_in("c".into(), "s".into(), "http://x", Duration::from_secs(5), |_| async { Ok(()) }, cancel)
                .await;
        assert_eq!(r.unwrap_err(), Failed::Abandoned("another sign-in started".into()));

        let (_keep, cancel) = oneshot::channel();
        let r = sign_in(
            "c".into(),
            "s".into(),
            "http://x",
            Duration::from_millis(50),
            |_| async { Ok(()) },
            cancel,
        )
        .await;
        assert!(matches!(r, Err(Failed::Abandoned(_))));

        let (_keep, cancel) = oneshot::channel();
        let r = sign_in(
            "c".into(),
            "s".into(),
            "http://x",
            Duration::from_secs(5),
            |_| async { Err("no Web".into()) },
            cancel,
        )
        .await;
        assert!(matches!(r, Err(Failed::Unreachable(e)) if e.contains("no Web")));
    }
}

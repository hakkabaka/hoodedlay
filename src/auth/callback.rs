//! One-shot loopback HTTP listener that receives the OAuth redirect.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use url::Url;

use super::AuthError;

pub struct CallbackServer {
    listener: TcpListener,
    path: String,
}

/// What the browser sent to the redirect URI.
#[derive(Debug, PartialEq)]
enum Callback {
    Code { code: String, state: String },
    Error(String),
    /// Some other path (e.g. /favicon.ico) or a malformed request.
    Ignore,
}

impl CallbackServer {
    /// Binds before the browser is opened, so a busy port fails fast.
    pub fn bind(redirect_uri: &Url) -> Result<Self, AuthError> {
        let port = redirect_uri.port().expect("validated in config");
        let addr = format!("127.0.0.1:{port}");
        let listener =
            TcpListener::bind(&addr).map_err(|source| AuthError::Bind { addr, source })?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            path: redirect_uri.path().to_owned(),
        })
    }

    /// Waits for the redirect and returns the authorization code once the
    /// `state` matches.
    pub fn wait_for_code(
        self,
        expected_state: &str,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<String, AuthError> {
        let deadline = Instant::now() + timeout;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(AuthError::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(AuthError::Timeout);
            }
            let stream = match self.listener.accept() {
                Ok((stream, _)) => stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            match self.handle(stream, expected_state) {
                Ok(Some(code)) => return Ok(code),
                Ok(None) => continue,
                Err(e) => return Err(e),
            }
        }
    }

    fn handle(&self, mut stream: TcpStream, expected_state: &str) -> Result<Option<String>, AuthError> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut line = String::new();
        // Only the request line matters. Cap it so a client can't feed us
        // forever, and skip slow or garbage clients instead of failing login.
        if BufReader::new(&stream).take(8 * 1024).read_line(&mut line).is_err() {
            return Ok(None);
        }
        match parse_request_line(&line, &self.path) {
            Callback::Ignore => {
                respond(&mut stream, "404 Not Found", "Not found.");
                Ok(None)
            }
            Callback::Error(err) => {
                respond(&mut stream, "200 OK", "Login was not completed. You can close this tab.");
                Err(AuthError::Denied(err))
            }
            Callback::Code { code, state } => {
                if state != expected_state {
                    respond(&mut stream, "400 Bad Request", "Login failed: state mismatch.");
                    return Err(AuthError::StateMismatch);
                }
                respond(
                    &mut stream,
                    "200 OK",
                    "Logged in to hoodedlay. You can close this tab.",
                );
                Ok(Some(code))
            }
        }
    }
}

fn parse_request_line(line: &str, expected_path: &str) -> Callback {
    let mut parts = line.split_whitespace();
    let (Some("GET"), Some(target)) = (parts.next(), parts.next()) else {
        return Callback::Ignore;
    };
    let Ok(url) = Url::parse("http://127.0.0.1").and_then(|base| base.join(target)) else {
        return Callback::Ignore;
    };
    if url.path() != expected_path {
        return Callback::Ignore;
    }
    let param = |name: &str| {
        url.query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
    };
    if let Some(error) = param("error") {
        let detail = param("error_description").unwrap_or_default();
        return Callback::Error(if detail.is_empty() {
            error
        } else {
            format!("{error}: {detail}")
        });
    }
    match (param("code"), param("state")) {
        (Some(code), Some(state)) => Callback::Code { code, state },
        _ => Callback::Ignore,
    }
}

/// Fixed, static messages only: nothing from the request is echoed back.
fn respond(stream: &mut TcpStream, status: &str, message: &str) {
    let body = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>hoodedlay</title></head>\
         <body style=\"font-family:sans-serif;padding:2em\"><p>{message}</p></body></html>"
    );
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_code_and_state() {
        assert_eq!(
            parse_request_line("GET /callback?code=abc&state=xyz HTTP/1.1\r\n", "/callback"),
            Callback::Code {
                code: "abc".into(),
                state: "xyz".into()
            }
        );
    }

    #[test]
    fn parses_error() {
        assert_eq!(
            parse_request_line(
                "GET /callback?error=access_denied&error_description=nope&state=s HTTP/1.1",
                "/callback"
            ),
            Callback::Error("access_denied: nope".into())
        );
    }

    #[test]
    fn ignores_other_paths_and_methods() {
        assert_eq!(parse_request_line("GET /favicon.ico HTTP/1.1", "/callback"), Callback::Ignore);
        assert_eq!(parse_request_line("POST /callback?code=a&state=b HTTP/1.1", "/callback"), Callback::Ignore);
        assert_eq!(parse_request_line("", "/callback"), Callback::Ignore);
    }

    #[test]
    fn end_to_end_over_loopback() {
        let redirect = Url::parse("http://127.0.0.1:0/callback").unwrap();
        // Port 0 isn't allowed by config; bind manually for the test.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = CallbackServer {
            listener,
            path: redirect.path().to_owned(),
        };
        let client = std::thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET /favicon.ico HTTP/1.1\r\n\r\n").unwrap();
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET /callback?code=the-code&state=st HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut out = String::new();
            std::io::Read::read_to_string(&mut s, &mut out).unwrap();
            out
        });
        let cancel = AtomicBool::new(false);
        let code = server
            .wait_for_code("st", Duration::from_secs(5), &cancel)
            .unwrap();
        assert_eq!(code, "the-code");
        assert!(client.join().unwrap().starts_with("HTTP/1.1 200 OK"));
    }

    #[test]
    fn rejects_wrong_state() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = CallbackServer {
            listener,
            path: "/callback".into(),
        };
        std::thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET /callback?code=c&state=evil HTTP/1.1\r\n\r\n").unwrap();
        });
        let cancel = AtomicBool::new(false);
        let err = server
            .wait_for_code("good", Duration::from_secs(5), &cancel)
            .unwrap_err();
        assert!(matches!(err, AuthError::StateMismatch));
    }
}

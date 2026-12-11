//! Logging in through the server's web page instead of typing the password
//! into the app (OAuth 2, through the oauth2 crate). The password, and a
//! passkey if the account uses one, never pass through the app. Two ways:
//!
//! - [`BrowserLogin`]: for an app with a browser on the same computer. It
//!   opens the server's approval page with PKCE; the page sends the
//!   browser back to a one-off listener on this computer
//!   (`http://127.0.0.1:PORT/callback`, RFC 8252 section 7.3), and the app
//!   trades the code it brings for a token.
//! - [`DeviceLogin`]: for a terminal, or a computer without a browser (RFC
//!   8628). The app shows a web address and a short code; the person opens
//!   the address on any device (a phone, say), logs in, and types the
//!   code. The app asks the server now and then until it is approved.
//!
//! Blocking calls, for front ends without an async runtime: run them off
//! the UI thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::Context;
use oauth2::basic::BasicClient;
use oauth2::{
    AuthUrl, AuthorizationCode, ClientId, CsrfToken, DeviceAuthorizationUrl, EndpointNotSet,
    EndpointSet, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope,
    StandardDeviceAuthorizationResponse, TokenResponse, TokenUrl,
};
use serde::Deserialize;

use crate::engine::{self, Event};
use crate::secret::Hidden;

/// Said when a server has no web pages to log in on.
pub const NO_WEB_LOGIN: &str =
    "This server does not offer logging in through the browser. Log in with your password instead";

/// The redirect URI registered: the server takes any port on it, as RFC
/// 8252 asks, and the app listens on one the system picks.
const LOOPBACK: &str = "http://127.0.0.1/callback";
/// What first-party apps ask for. The server leaves admin out of the page
/// for accounts that are not admins. `account` makes this app one of the
/// account's devices, as a password login does: the server trades the
/// token for a device token at the first login, so the app can set up and
/// open the account's keys. Other apps ask for less, and may only talk.
const SCOPES: [&str; 4] = ["read", "talk", "admin", "account"];
/// How long a browser login waits for the person, unless cancelled.
pub const BROWSER_WAIT: Duration = Duration::from_secs(15 * 60);

type CodeClient =
    BasicClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointSet>;
type DeviceClient =
    BasicClient<EndpointNotSet, EndpointSet, EndpointNotSet, EndpointNotSet, EndpointSet>;

/// The parts of the server's OAuth metadata used here.
#[derive(Deserialize)]
struct Metadata {
    authorization_endpoint: String,
    token_endpoint: String,
    app_registration_endpoint: String,
    #[serde(default)]
    device_authorization_endpoint: Option<String>,
}

#[derive(Deserialize)]
struct Registered {
    client_id: String,
}

/// A server found and this app registered with it.
struct Registration {
    runtime: tokio::runtime::Runtime,
    http: reqwest::Client,
    websocket: String,
    base: String,
    meta: Metadata,
    client_id: String,
}

impl Registration {
    /// Finds the server (`server` as typed, or else from `address`) and
    /// registers the app as `app_name`.
    fn new(server: &str, address: &str, app_name: &str) -> anyhow::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let http = crate::transport::http_client()
            .timeout(Duration::from_secs(20))
            // The token request must not follow redirects (RFC 6749, 3.2).
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let (websocket, base, meta, client_id) = runtime.block_on(async {
            let websocket = engine::find_server(server, address, &mut |_: Event| {}).await?;
            let base = engine::web_base(&websocket).context("the server address is not valid")?;
            // A server whose web pages are off says so in its discovery
            // document; one that says nothing is tried.
            if let Ok(doc) = engine::discover_at(&format!("{base}/.well-known/heimdall")).await
                && !doc.web_login
            {
                anyhow::bail!(NO_WEB_LOGIN);
            }
            let meta: Metadata = http
                .get(format!("{base}/.well-known/oauth-authorization-server"))
                .send()
                .await?
                .error_for_status()
                .context(NO_WEB_LOGIN)?
                .json()
                .await?;
            let registered: Registered = http
                .post(rebase(&meta.app_registration_endpoint, &base))
                .json(&serde_json::json!({
                    "client_name": app_name,
                    "redirect_uris": LOOPBACK,
                    "scopes": SCOPES.join(" "),
                    "token_endpoint_auth_method": "none",
                }))
                .send()
                .await?
                .error_for_status()
                .context("the server would not register this app")?
                .json()
                .await?;
            anyhow::Ok((websocket, base, meta, registered.client_id))
        })?;
        Ok(Registration {
            runtime,
            http,
            websocket,
            base,
            meta,
            client_id,
        })
    }

    fn token_url(&self) -> anyhow::Result<TokenUrl> {
        Ok(TokenUrl::new(rebase(
            &self.meta.token_endpoint,
            &self.base,
        ))?)
    }
}

/// Waits until `cancel` is set.
async fn cancelled(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

// --- in the browser on this computer -----------------------------------

/// A browser login waiting for the browser to come back.
pub struct BrowserLogin {
    /// Open this in the browser.
    pub url: String,
    /// Where the app will connect once logged in.
    pub websocket: String,
    client: CodeClient,
    verifier: PkceCodeVerifier,
    state: CsrfToken,
    listener: tiny_http::Server,
    registration: Registration,
}

/// What the browser is shown when it comes back: a short page, readable
/// in any browser and screen reader, with no scripts.
fn page(title: &str, text: &str) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let html = format!(
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta name=\"color-scheme\" content=\"light dark\">\
         <title>{title} - Heimdall</title></head>\
         <body><main><h1>{title}</h1><p>{text}</p></main></body></html>\n",
        title = escape(title),
        text = escape(text),
    );
    let header = |name: &str, value: &str| {
        tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("a valid header")
    };
    tiny_http::Response::from_data(html.into_bytes())
        .with_header(header("Content-Type", "text/html; charset=utf-8"))
        .with_header(header("Cache-Control", "no-store"))
        .with_header(header("Referrer-Policy", "no-referrer"))
        .with_header(header(
            "Content-Security-Policy",
            "default-src 'none'; frame-ancestors 'none'",
        ))
}

/// What the browser brought back.
#[derive(Debug, PartialEq, Eq)]
enum Callback {
    Code(String),
    /// The person said no, or the server could not ask them.
    Refused(String),
    /// Not for this login (a wrong state, another path): ignored.
    Other,
}

/// Reads the browser's request for `path_and_query`, for the login whose
/// state is `state`.
fn callback(path_and_query: &str, state: &str) -> Callback {
    let Ok(url) = reqwest::Url::parse(&format!("http://127.0.0.1{path_and_query}")) else {
        return Callback::Other;
    };
    if url.path() != "/callback" {
        return Callback::Other;
    }
    let get = |key: &str| {
        url.query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    };
    // Another page cannot send this browser here with a code of its own
    // choosing: the state is random, and only the server's page has it.
    if get("state").as_deref() != Some(state) {
        return Callback::Other;
    }
    if let Some(code) = get("code").filter(|c| !c.is_empty()) {
        return Callback::Code(code);
    }
    let error = get("error").unwrap_or_else(|| "no code".into());
    Callback::Refused(match error.as_str() {
        "access_denied" => "You did not allow the app on the page".into(),
        _ => format!(
            "The server could not log the app in ({})",
            engine::printable(&error)
                .chars()
                .take(100)
                .collect::<String>()
        ),
    })
}

impl BrowserLogin {
    /// Finds the server (`server` as typed, or else from `address`),
    /// registers the app as `app_name`, starts listening for the browser
    /// on this computer, and makes the address to open.
    pub fn start(server: &str, address: &str, app_name: &str) -> anyhow::Result<Self> {
        let registration = Registration::new(server, address, app_name)?;
        let listener = tiny_http::Server::http("127.0.0.1:0")
            .map_err(|e| anyhow::anyhow!("could not listen for the browser: {e}"))?;
        let port = listener
            .server_addr()
            .to_ip()
            .context("could not listen for the browser")?
            .port();
        let client = BasicClient::new(ClientId::new(registration.client_id.clone()))
            .set_auth_uri(AuthUrl::new(rebase(
                &registration.meta.authorization_endpoint,
                &registration.base,
            ))?)
            .set_token_uri(registration.token_url()?)
            .set_redirect_uri(RedirectUrl::new(format!(
                "http://127.0.0.1:{port}/callback"
            ))?);
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let (url, state) = client
            .authorize_url(CsrfToken::new_random)
            .add_scopes(SCOPES.iter().map(|s| Scope::new(s.to_string())))
            .set_pkce_challenge(challenge)
            .url();
        Ok(BrowserLogin {
            url: url.to_string(),
            websocket: registration.websocket.clone(),
            client,
            verifier,
            state,
            listener,
            registration,
        })
    }

    /// Waits for the browser to come back from the server's page, for up to
    /// `wait` or until `cancel` is set, and trades what it brings for a
    /// login token.
    pub fn finish(self, cancel: &AtomicBool, wait: Duration) -> anyhow::Result<Hidden> {
        let started = Instant::now();
        let code = loop {
            if cancel.load(Ordering::Relaxed) {
                anyhow::bail!("Browser login cancelled");
            }
            if started.elapsed() >= wait {
                anyhow::bail!("The browser did not come back in time. Try again");
            }
            let Some(request) = self
                .listener
                .recv_timeout(Duration::from_millis(200))
                .context("listening for the browser")?
            else {
                continue;
            };
            match callback(request.url(), self.state.secret()) {
                Callback::Code(code) => {
                    let _ = request.respond(page(
                        "Logged in",
                        "The Heimdall app is logging in. You can close this tab and go back to the app.",
                    ));
                    break code;
                }
                Callback::Refused(why) => {
                    let _ = request.respond(page(
                        "Not logged in",
                        &format!("{why}. You can close this tab and go back to the app."),
                    ));
                    anyhow::bail!("{why}");
                }
                Callback::Other => {
                    let _ = request
                        .respond(page("Not found", "There is nothing here.").with_status_code(404));
                }
            }
        };
        let Registration { runtime, http, .. } = self.registration;
        let send = |request: oauth2::HttpRequest| send(&http, request);
        let token = runtime
            .block_on(
                self.client
                    .exchange_code(AuthorizationCode::new(code))
                    .set_pkce_verifier(self.verifier)
                    .request_async(&send),
            )
            .map_err(|e| anyhow::anyhow!("the server did not log the app in: {e}"))?;
        Ok(Hidden::new(token.access_token().secret().clone()))
    }
}

// --- approved on another device ----------------------------------------

/// A login waiting to be approved on another device, with a code.
pub struct DeviceLogin {
    /// The code to type on the page, such as BCDF-GHJK.
    pub user_code: String,
    /// The page to open, on any device.
    pub verification_uri: String,
    /// The page with the code filled in, for a QR code or a link.
    pub verification_uri_complete: Option<String>,
    /// How long the code lasts.
    pub expires_in: Duration,
    /// Where the app will connect once logged in.
    pub websocket: String,
    client: DeviceClient,
    details: StandardDeviceAuthorizationResponse,
    registration: Registration,
}

impl DeviceLogin {
    /// Finds the server (`server` as typed, or else from `address`),
    /// registers the app as `app_name`, and gets a code to approve.
    pub fn start(server: &str, address: &str, app_name: &str) -> anyhow::Result<Self> {
        let registration = Registration::new(server, address, app_name)?;
        let endpoint = registration
            .meta
            .device_authorization_endpoint
            .as_deref()
            .context("This server does not offer approving a login from another device. Update the server, or log in with your password")?;
        let client = BasicClient::new(ClientId::new(registration.client_id.clone()))
            .set_device_authorization_url(DeviceAuthorizationUrl::new(rebase(
                endpoint,
                &registration.base,
            ))?)
            .set_token_uri(registration.token_url()?);
        let http = registration.http.clone();
        let send = |request: oauth2::HttpRequest| send(&http, request);
        let details: StandardDeviceAuthorizationResponse = registration
            .runtime
            .block_on(
                client
                    .exchange_device_code()
                    .add_scopes(SCOPES.iter().map(|s| Scope::new(s.to_string())))
                    .request_async(&send),
            )
            .map_err(|e| anyhow::anyhow!("the server would not start the login: {e}"))?;
        Ok(DeviceLogin {
            user_code: details.user_code().secret().clone(),
            verification_uri: details.verification_uri().to_string(),
            verification_uri_complete: details
                .verification_uri_complete()
                .map(|u| u.secret().clone()),
            expires_in: details.expires_in(),
            websocket: registration.websocket.clone(),
            client,
            details,
            registration,
        })
    }

    /// Asks the server now and then, as often as it allows, until the code
    /// is approved (a login token), turned down, expires, or `cancel` is
    /// set.
    pub fn finish(self, cancel: &AtomicBool) -> anyhow::Result<Hidden> {
        let Registration { runtime, http, .. } = self.registration;
        let send = |request: oauth2::HttpRequest| send(&http, request);
        let token = runtime.block_on(async {
            let asking = self
                .client
                .exchange_device_access_token(&self.details)
                .request_async(&send, tokio::time::sleep, Some(self.details.expires_in()));
            tokio::select! {
                token = asking => token.map_err(|e| match &e {
                    oauth2::RequestTokenError::ServerResponse(r) => match r.error() {
                        oauth2::DeviceCodeErrorResponseType::AccessDenied => {
                            anyhow::anyhow!("The login was turned down on the page")
                        }
                        oauth2::DeviceCodeErrorResponseType::ExpiredToken => {
                            anyhow::anyhow!("The code expired before it was approved. Try again")
                        }
                        _ => anyhow::anyhow!("the server did not log the app in: {e}"),
                    },
                    _ => anyhow::anyhow!("the server did not log the app in: {e}"),
                }),
                _ = cancelled(cancel) => Err(anyhow::anyhow!("Login cancelled")),
            }
        })?;
        Ok(Hidden::new(token.access_token().secret().clone()))
    }
}

/// An endpoint on the host we reached the server at, over the scheme we
/// reached it with: a server not told its public address says https even
/// when it is a plain test server. Never from https down to http, though,
/// except for a test server on this computer or the local network: the
/// code and token would go in the clear.
fn rebase(endpoint: &str, base: &str) -> String {
    let (Ok(mut url), Ok(base)) = (reqwest::Url::parse(endpoint), reqwest::Url::parse(base)) else {
        return endpoint.to_string();
    };
    let downgrade = url.scheme() == "https" && base.scheme() != "https";
    let local = base.host_str().is_some_and(engine::is_local_host);
    if url.host_str() == base.host_str() && url.port() == base.port() && (!downgrade || local) {
        let _ = url.set_scheme(base.scheme());
    }
    url.to_string()
}

/// oauth2's HTTP requests, sent with reqwest.
async fn send(
    http: &reqwest::Client,
    request: oauth2::HttpRequest,
) -> Result<oauth2::HttpResponse, reqwest::Error> {
    let (parts, body) = request.into_parts();
    let response = http
        .request(parts.method, parts.uri.to_string())
        .headers(parts.headers)
        .body(body)
        .send()
        .await?;
    let mut answer = http::Response::builder().status(response.status());
    for (name, value) in response.headers() {
        answer = answer.header(name, value);
    }
    let body = response.bytes().await?.to_vec();
    Ok(answer
        .body(body)
        .expect("a status and headers taken from a response make a response"))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::time::Duration;

    use super::{BrowserLogin, Callback, DeviceLogin, callback, rebase};

    /// What the pretend server's token endpoint does for a device code.
    #[derive(Clone, Copy, PartialEq)]
    enum Answer {
        /// Pending once, then a token.
        Approve,
        Deny,
        Expire,
    }

    /// A pretend Heimdall server's OAuth endpoints, on a port of this
    /// computer: enough of RFC 8414, 6749, 7636 and 8628 for the app's
    /// side. Answers until the test ends.
    fn pretend_server(answer: Answer) -> (String, Arc<AtomicU32>) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        let polls = Arc::new(AtomicU32::new(0));
        let counted = polls.clone();
        let json = |body: serde_json::Value, status: u16| {
            tiny_http::Response::from_data(body.to_string().into_bytes())
                .with_status_code(status)
                .with_header(
                    tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
                        .unwrap(),
                )
        };
        let me = base.clone();
        std::thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let mut body = String::new();
                let _ = request.as_reader().read_to_string(&mut body);
                let form: Vec<(String, String)> = reqwest::Url::parse(&format!("http://x/?{body}"))
                    .unwrap()
                    .query_pairs()
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect();
                let get = |key: &str| {
                    form.iter()
                        .find(|(k, _)| k == key)
                        .map(|(_, v)| v.as_str())
                        .unwrap_or("")
                };
                let path = request.url().split('?').next().unwrap_or("").to_string();
                let response = match path.as_str() {
                    "/.well-known/heimdall" => json(
                        serde_json::json!({
                            "domain": "example.org",
                            "websocket": format!("ws://127.0.0.1:{port}/ws"),
                            "protocol": heimdall_proto::PROTOCOL_VERSION,
                            "web_login": true,
                        }),
                        200,
                    ),
                    "/.well-known/oauth-authorization-server" => json(
                        serde_json::json!({
                            "issuer": me,
                            "authorization_endpoint": format!("{me}/oauth/authorize"),
                            "token_endpoint": format!("{me}/oauth/token"),
                            "app_registration_endpoint": format!("{me}/api/v1/apps"),
                            "device_authorization_endpoint": format!("{me}/oauth/device"),
                        }),
                        200,
                    ),
                    "/api/v1/apps" => {
                        assert!(body.contains("http://127.0.0.1/callback"), "{body}");
                        json(serde_json::json!({ "client_id": "app-1" }), 200)
                    }
                    "/oauth/device" => {
                        assert_eq!(get("client_id"), "app-1");
                        assert_eq!(get("scope"), "read talk admin account");
                        json(
                            serde_json::json!({
                                "device_code": "secret-device-code",
                                "user_code": "BCDF-GHJK",
                                "verification_uri": format!("{me}/device"),
                                "verification_uri_complete": format!("{me}/device?code=BCDF-GHJK"),
                                "expires_in": 900,
                                "interval": 1,
                            }),
                            200,
                        )
                    }
                    "/oauth/token" => match get("grant_type") {
                        "authorization_code" => {
                            // PKCE: the verifier must come with the code.
                            if get("code") == "the-code" && !get("code_verifier").is_empty() {
                                json(
                                    serde_json::json!({ "access_token": "browser-token", "token_type": "Bearer" }),
                                    200,
                                )
                            } else {
                                json(serde_json::json!({ "error": "invalid_grant" }), 400)
                            }
                        }
                        "urn:ietf:params:oauth:grant-type:device_code" => {
                            assert_eq!(get("device_code"), "secret-device-code");
                            let n = counted.fetch_add(1, Ordering::SeqCst);
                            match answer {
                                Answer::Approve if n >= 1 => json(
                                    serde_json::json!({ "access_token": "device-token", "token_type": "Bearer" }),
                                    200,
                                ),
                                Answer::Approve => json(
                                    serde_json::json!({ "error": "authorization_pending" }),
                                    400,
                                ),
                                Answer::Deny => {
                                    json(serde_json::json!({ "error": "access_denied" }), 400)
                                }
                                Answer::Expire => {
                                    json(serde_json::json!({ "error": "expired_token" }), 400)
                                }
                            }
                        }
                        other => panic!("grant type {other}"),
                    },
                    other => panic!("nothing at {other}"),
                };
                let _ = request.respond(response);
            }
        });
        (format!("ws://127.0.0.1:{port}/ws"), polls)
    }

    /// A browser opening `url`: its status and page.
    fn browse(url: &str) -> (u16, String) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let response = reqwest::get(url).await.unwrap();
            let status = response.status().as_u16();
            (status, response.text().await.unwrap())
        })
    }

    #[test]
    fn browser_login_comes_back_to_this_computer() {
        let (server, _) = pretend_server(Answer::Approve);
        let login = BrowserLogin::start(&server, "kim@example.org", "Heimdall test").unwrap();
        let url = reqwest::Url::parse(&login.url).unwrap();
        let get = |key: &str| {
            url.query_pairs()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.into_owned())
                .unwrap()
        };
        assert_eq!(get("code_challenge_method"), "S256");
        let redirect = reqwest::Url::parse(&get("redirect_uri")).unwrap();
        assert_eq!(redirect.host_str(), Some("127.0.0.1"));
        assert_eq!(redirect.path(), "/callback");
        let state = get("state");

        // The browser, sent back by the server's page. First someone else
        // trying a code of their own: ignored.
        let browser = std::thread::spawn(move || {
            let http = browse;
            let wrong = format!("{redirect}?code=evil&state=guess");
            assert_eq!(http(&wrong).0, 404);
            let right = format!("{redirect}?code=the-code&state={state}");
            http(&right)
        });
        let token = login
            .finish(&AtomicBool::new(false), Duration::from_secs(10))
            .unwrap();
        assert_eq!(token, "browser-token");
        let (status, page) = browser.join().unwrap();
        assert_eq!(status, 200);
        assert!(page.contains("close this tab"), "{page}");
    }

    #[test]
    fn browser_login_can_be_cancelled_or_turned_down() {
        let (server, _) = pretend_server(Answer::Approve);
        let login = BrowserLogin::start(&server, "kim@example.org", "Heimdall test").unwrap();
        let cancel = AtomicBool::new(true);
        let e = login.finish(&cancel, Duration::from_secs(10)).unwrap_err();
        assert!(e.to_string().contains("cancelled"), "{e}");

        let login = BrowserLogin::start(&server, "kim@example.org", "Heimdall test").unwrap();
        let url = reqwest::Url::parse(&login.url).unwrap();
        let get = |key: &str| {
            url.query_pairs()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.into_owned())
                .unwrap()
        };
        let back = format!(
            "{}?error=access_denied&state={}",
            get("redirect_uri"),
            get("state")
        );
        let browser = std::thread::spawn(move || browse(&back));
        let e = login
            .finish(&AtomicBool::new(false), Duration::from_secs(10))
            .unwrap_err();
        assert!(e.to_string().contains("did not allow"), "{e}");
        assert!(browser.join().unwrap().1.contains("Not logged in"));
    }

    #[test]
    fn device_login_waits_for_approval() {
        let (server, polls) = pretend_server(Answer::Approve);
        let login = DeviceLogin::start(&server, "kim@example.org", "Heimdall test").unwrap();
        assert_eq!(login.user_code, "BCDF-GHJK");
        assert!(login.verification_uri.ends_with("/device"));
        assert_eq!(login.expires_in, Duration::from_secs(900));
        assert_eq!(
            login.finish(&AtomicBool::new(false)).unwrap(),
            "device-token"
        );
        assert!(
            polls.load(Ordering::SeqCst) >= 2,
            "asked again after pending"
        );

        for (answer, words) in [(Answer::Deny, "turned down"), (Answer::Expire, "expired")] {
            let (server, _) = pretend_server(answer);
            let login = DeviceLogin::start(&server, "kim@example.org", "Heimdall test").unwrap();
            let e = login.finish(&AtomicBool::new(false)).unwrap_err();
            assert!(e.to_string().contains(words), "{e}");
        }
        let (server, _) = pretend_server(Answer::Approve);
        let login = DeviceLogin::start(&server, "kim@example.org", "Heimdall test").unwrap();
        let e = login.finish(&AtomicBool::new(true)).unwrap_err();
        assert!(e.to_string().contains("cancelled"), "{e}");
    }

    #[test]
    fn endpoints_keep_the_scheme_we_used() {
        assert_eq!(
            rebase(
                "https://127.0.0.1:7373/oauth/token",
                "http://127.0.0.1:7373"
            ),
            "http://127.0.0.1:7373/oauth/token"
        );
        assert_eq!(
            rebase(
                "https://heimdall.example.org/oauth/token",
                "https://heimdall.example.org"
            ),
            "https://heimdall.example.org/oauth/token"
        );
        // Not down to plain http on a host out on the internet.
        assert_eq!(
            rebase(
                "https://heimdall.example.org/oauth/token",
                "http://heimdall.example.org"
            ),
            "https://heimdall.example.org/oauth/token"
        );
        // Elsewhere: left alone.
        assert_eq!(
            rebase(
                "https://auth.example.net/oauth/token",
                "http://127.0.0.1:7373"
            ),
            "https://auth.example.net/oauth/token"
        );
    }

    #[test]
    fn the_browser_coming_back() {
        assert_eq!(
            callback("/callback?code=abc&state=s1", "s1"),
            Callback::Code("abc".into())
        );
        // Someone else's state, or none: not this login's.
        assert_eq!(
            callback("/callback?code=abc&state=s2", "s1"),
            Callback::Other
        );
        assert_eq!(callback("/callback?code=abc", "s1"), Callback::Other);
        assert_eq!(callback("/favicon.ico", "s1"), Callback::Other);
        assert!(matches!(
            callback("/callback?error=access_denied&state=s1", "s1"),
            Callback::Refused(why) if why.contains("did not allow")
        ));
    }
}

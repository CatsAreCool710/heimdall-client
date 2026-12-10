//! Logging in through the server's web page instead of typing the password
//! into the app (OAuth 2 with PKCE, through the oauth2 crate).
//!
//! The app registers itself with the server, shows the person a web
//! address to open in any browser (on a phone, say), and they log in there
//! and allow the app. The page shows a code, which they type back into the
//! app; the app trades it for a token and logs in with that. The password
//! never passes through the app.
//!
//! Blocking calls, for front ends without an async runtime: run them off
//! the UI thread.

use anyhow::Context;
use oauth2::basic::BasicClient;
use oauth2::{
    AuthUrl, AuthorizationCode, ClientId, CsrfToken, EndpointNotSet, EndpointSet,
    PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope, TokenResponse, TokenUrl,
};
use serde::Deserialize;

use crate::engine::{self, Event};

/// Said when a server has no web pages to log in on.
pub const NO_WEB_LOGIN: &str =
    "This server does not offer logging in through the browser. Log in with your password instead";

/// The redirect URI that has the server show the code to copy.
const OOB: &str = "urn:ietf:wg:oauth:2.0:oob";
/// What first-party apps ask for. The server leaves admin out of the page
/// for accounts that are not admins.
const SCOPES: [&str; 3] = ["read", "talk", "admin"];

type Client = BasicClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointSet>;

/// A browser login waiting for its code.
pub struct BrowserLogin {
    /// Open this in a browser.
    pub url: String,
    /// Where the app will connect once logged in.
    pub websocket: String,
    client: Client,
    verifier: PkceCodeVerifier,
    http: reqwest::Client,
    runtime: tokio::runtime::Runtime,
}

/// The parts of the server's OAuth metadata used here.
#[derive(Deserialize)]
struct Metadata {
    authorization_endpoint: String,
    token_endpoint: String,
    app_registration_endpoint: String,
}

#[derive(Deserialize)]
struct Registered {
    client_id: String,
}

impl BrowserLogin {
    /// Finds the server (`server` as typed, or else from `address`),
    /// registers the app as `app_name`, and makes the address to open.
    pub fn start(server: &str, address: &str, app_name: &str) -> anyhow::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            // The token request must not follow redirects (RFC 6749, 3.2).
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let (websocket, client) = runtime.block_on(async {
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
                    "redirect_uris": OOB,
                    "scopes": SCOPES.join(" "),
                    "token_endpoint_auth_method": "none",
                }))
                .send()
                .await?
                .error_for_status()
                .context("the server would not register this app")?
                .json()
                .await?;
            let client = BasicClient::new(ClientId::new(registered.client_id))
                .set_auth_uri(AuthUrl::new(rebase(&meta.authorization_endpoint, &base))?)
                .set_token_uri(TokenUrl::new(rebase(&meta.token_endpoint, &base))?)
                .set_redirect_uri(RedirectUrl::new(OOB.into())?);
            anyhow::Ok((websocket, client))
        })?;
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let (url, _state) = client
            .authorize_url(CsrfToken::new_random)
            .add_scopes(SCOPES.iter().map(|s| Scope::new(s.to_string())))
            .set_pkce_challenge(challenge)
            .url();
        Ok(BrowserLogin {
            url: url.to_string(),
            websocket,
            client,
            verifier,
            http,
            runtime,
        })
    }

    /// Trades the code the page showed for a login token.
    pub fn finish(self, code: &str) -> anyhow::Result<String> {
        let http = self.http;
        let send = |request: oauth2::HttpRequest| send(&http, request);
        let token = self
            .runtime
            .block_on(
                self.client
                    .exchange_code(AuthorizationCode::new(code.trim().to_string()))
                    .set_pkce_verifier(self.verifier)
                    .request_async(&send),
            )
            .map_err(|e| anyhow::anyhow!("the server did not take that code: {e}"))?;
        Ok(token.access_token().secret().clone())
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
    use super::rebase;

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
}

//! Embedded-WebView authorization-code flow: the provider's authorize page
//! runs in an embedded WebView and the final redirect (OOB `urn:` for
//! Microsoft, loopback `http://127.0.0.1:<port>/` for Google Desktop
//! clients) is captured by intercepting `NavigationStarting`. No local
//! HTTP listener and no portal registration of the redirect are needed:
//! Google Desktop clients accept any loopback port, Microsoft public
//! clients accept the OOB urn. PKCE + `state` + `nonce` bind the captured
//! code to the round; the token exchange is the ordinary one.

use crate::error::{CoreError, Result};
use crate::models::Provider;
use crate::oauth::flow::{exchange_code, parse_exchange_response, random_string, urlencode};
use crate::oauth::providers::{self, OAuthProviderConfig};
use base64::Engine;
use sha2::Digest;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmbeddedKind {
    /// `urn:ietf:wg:oauth:2.0:oob` (Microsoft).
    Oob,
    /// `http://127.0.0.1:<port>/` or `http://localhost:<port>/` (Google Desktop).
    Loopback,
}

#[derive(Clone, Debug)]
pub struct PendingEmbeddedAuth {
    pub provider: Provider,
    pub kind: EmbeddedKind,
    pub auth_url: String,
    pub redirect_uri: String,
    pub code_verifier: String,
    pub nonce: String,
    pub state: String,
    pub scopes: Vec<String>,
    pub client_id: String,
    pub client_secret: Option<String>,
}

/// Pick a free loopback port and format the Desktop-client redirect. The
/// listener is dropped immediately; Google validates only the scheme/host
/// shape for Desktop clients, not that anything listens yet.
pub fn free_loopback_redirect_uri() -> Result<String> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| CoreError::Auth(format!("embedded loopback port: {e}")))?;
    let port = listener.local_addr()?.port();
    Ok(format!("http://127.0.0.1:{port}/"))
}

pub async fn authorize_embedded(
    provider: Provider,
    client_id: &str,
    client_secret: Option<&str>,
    scopes: &[&str],
    login_hint: Option<&str>,
    open_url: impl FnOnce(String) -> std::result::Result<(), String> + Send,
) -> Result<PendingEmbeddedAuth> {
    let cfg = providers::for_provider(provider)
        .ok_or_else(|| CoreError::Auth("provider does not use oauth".into()))?;
    let client_id = client_id.trim();
    if client_id.is_empty() {
        return Err(CoreError::Auth("OAuth client ID is required".into()));
    }
    let client_secret = client_secret
        .map(str::trim)
        .filter(|secret| !secret.is_empty())
        .map(str::to_owned);
    let kind = if provider == Provider::Gmail {
        EmbeddedKind::Loopback
    } else {
        EmbeddedKind::Oob
    };
    let redirect_uri = match kind {
        EmbeddedKind::Loopback => free_loopback_redirect_uri()?,
        EmbeddedKind::Oob => crate::oauth::flow::OAUTH_OOB_REDIRECT_URI.to_owned(),
    };
    let verifier = random_string(64);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(sha2::Sha256::digest(verifier.as_bytes()));
    let state = random_string(32);
    let nonce = random_string(32);
    let scope_param = scopes.join(" ");

    let mut auth_url = format!(
        "{}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&nonce={}&code_challenge={}&code_challenge_method=S256",
        cfg.auth_url,
        urlencode(client_id),
        urlencode(&redirect_uri),
        urlencode(&scope_param),
        urlencode(&state),
        urlencode(&nonce),
        urlencode(&challenge),
    );
    if provider == Provider::Gmail {
        // access_type=offline is what makes Google return a refresh_token;
        // prompt=consent forces a fresh one on every sign-in.
        auth_url.push_str("&access_type=offline&prompt=consent&include_granted_scopes=true");
    }
    if let Some(hint) = login_hint {
        auth_url.push_str(&format!("&login_hint={}", urlencode(hint)));
    } else if provider == Provider::Microsoft {
        auth_url.push_str("&prompt=select_account");
    }

    tracing::info!(
        ?provider,
        %redirect_uri,
        scopes = %scope_param,
        "oauth: opening embedded webview for sign-in"
    );
    open_url(auth_url.clone())
        .map_err(|error| CoreError::Auth(format!("could not open embedded sign-in: {error}")))?;

    Ok(PendingEmbeddedAuth {
        provider,
        kind,
        auth_url,
        redirect_uri,
        code_verifier: verifier,
        nonce,
        state,
        scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
        client_id: client_id.to_owned(),
        client_secret,
    })
}

pub async fn finish_embedded_code(pending: PendingEmbeddedAuth, code: &str) -> Result<crate::oauth::flow::OAuthOutcome> {
    finish_embedded_code_with_exchange(pending, code, exchange_code).await
}

async fn finish_embedded_code_with_exchange<F>(
    pending: PendingEmbeddedAuth,
    code: &str,
    exchange: impl FnOnce(&'static str, Vec<(String, String)>) -> F,
) -> Result<crate::oauth::flow::OAuthOutcome>
where
    F: std::future::Future<Output = Result<String>>,
{
    let cfg: &OAuthProviderConfig = providers::for_provider(pending.provider)
        .ok_or_else(|| CoreError::Auth("provider does not use oauth".into()))?;
    let auth_code = code.trim().to_owned();
    if auth_code.is_empty() {
        return Err(CoreError::Auth("paste the authorization code from the sign-in window".into()));
    }
    let mut form = vec![
        ("grant_type".to_string(), "authorization_code".to_string()),
        ("code".to_string(), auth_code),
        ("redirect_uri".to_string(), pending.redirect_uri),
        ("client_id".to_string(), pending.client_id.clone()),
        ("code_verifier".to_string(), pending.code_verifier),
    ];
    if let Some(cs) = pending.client_secret.as_ref() {
        form.push(("client_secret".to_string(), cs.clone()));
    }
    if pending.provider == Provider::Microsoft && !pending.scopes.is_empty() {
        form.push(("scope".to_string(), pending.scopes.join(" ")));
    }
    let body = exchange(cfg.token_url, form).await?;
    let tok = parse_exchange_response(&body)?;
    crate::oauth::tokens::validate_token_fields(
        &tok.access_token,
        tok.expires_in,
        tok.refresh_token.as_deref(),
    )?;
    let id_token = tok.id_token.as_deref().ok_or_else(|| {
        CoreError::Auth(format!("{} did not return an identity token", pending.provider.as_str()))
    })?;
    let verified = crate::oauth::id_token::verify(pending.provider, id_token, &pending.client_id, &pending.nonce).await?;
    if tok.refresh_token.is_none() {
        return Err(CoreError::Auth(
            "provider did not return an offline refresh token; reconnect and grant access".into(),
        ));
    }
    Ok(crate::oauth::flow::OAuthOutcome {
        email: verified.email,
        display_name: verified.display_name,
        avatar_url: verified.avatar_url.and_then(|u| crate::oauth::flow::valid_google_avatar_url(&u)),
        microsoft_tenant: verified.tenant,
        access_token: tok.access_token,
        expires_in: tok.expires_in,
        refresh_token: tok.refresh_token,
        client_id: pending.client_id,
        client_secret: pending.client_secret,
    })
}

// ExchangeResponse fields are private to flow.rs; re-export a local alias
// via the parse helper is enough because finish reads through it.

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn gmail_embedded_url_is_loopback_pkce_offline_consent() {
        let mut opened = None;
        let pending = authorize_embedded(
            Provider::Gmail,
            providers::GMAIL_THUNDERBIRD_DESKTOP_CLIENT_ID,
            Some(providers::GMAIL_THUNDERBIRD_DESKTOP_CLIENT_SECRET),
            providers::GOOGLE.scopes,
            None,
            |url| {
                opened = Some(url);
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(pending.kind, EmbeddedKind::Loopback);
        assert!(pending.redirect_uri.starts_with("http://127.0.0.1:"));
        let parsed = url::Url::parse(&opened.unwrap()).unwrap();
        let q: std::collections::HashMap<_, _> = parsed.query_pairs().collect();
        assert_eq!(q["client_id"], providers::GMAIL_THUNDERBIRD_DESKTOP_CLIENT_ID);
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(q["access_type"], "offline");
        assert_eq!(q["prompt"], "consent");
        assert!(q["scope"].contains("https://mail.google.com/"));
    }

    #[test]
    fn microsoft_embedded_url_is_oob_select_account() {
        let mut opened = None;
        let rt = tokio::runtime::Runtime::new().unwrap();
        let pending = rt
            .block_on(authorize_embedded(
                Provider::Microsoft,
                providers::MICROSOFT_LOOPBACK_DEFAULT_CLIENT_ID,
                None,
                providers::MICROSOFT.scopes,
                None,
                |url| {
                    opened = Some(url);
                    Ok(())
                },
            ))
            .unwrap();
        assert_eq!(pending.kind, EmbeddedKind::Oob);
        assert_eq!(pending.redirect_uri, crate::oauth::flow::OAUTH_OOB_REDIRECT_URI);
        let parsed = url::Url::parse(&opened.unwrap()).unwrap();
        let q: std::collections::HashMap<_, _> = parsed.query_pairs().collect();
        assert_eq!(q["prompt"], "select_account");
    }

    #[test]
    fn gmail_embedded_credentials_fall_back_to_thunderbird_desktop_pair() {
        let (id, secret) = providers::resolve_gmail_embedded_credentials(None).unwrap();
        assert_eq!(id, providers::GMAIL_THUNDERBIRD_DESKTOP_CLIENT_ID);
        assert_eq!(secret.as_deref(), Some(providers::GMAIL_THUNDERBIRD_DESKTOP_CLIENT_SECRET));
    }
}

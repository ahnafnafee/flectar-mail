//! Embedded out-of-band (`urn:ietf:wg:oauth:2.0:oob`) authorization code
//! capture types and parsers.
//!
//! Used by the Windows WebView2 OOB capture host and by `Core`'s Outlook Graph
//! connect fallthrough orchestration. Kept platform-independent so every
//! platform compiles and tests the parsing and fallthrough rules.

use crate::oauth::flow::OAUTH_OOB_REDIRECT_URI;

/// One-line notice shown above the paste field when embedded WebView2 capture
/// is unavailable or fails to initialize.
pub const EMBEDDED_UNAVAILABLE_NOTICE: &str =
    "Embedded sign-in is unavailable here. Continue in your browser.";

/// Status message shown when the user closes the embedded sign-in window
/// without completing sign-in.
pub const EMBEDDED_CANCELLED_MESSAGE: &str = "Sign-in was canceled.";

/// Pending-state copy shown while the embedded Microsoft sign-in window is open.
pub const EMBEDDED_PENDING_PROMPT: &str = "Finish sign-in in the Microsoft window.";

/// Outcome reported by a platform's embedded OOB sign-in host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OobCaptureResult {
    /// Authorization code captured automatically (via `NavigationStarting`
    /// interception or fallback DOM/text read).
    Captured(String),
    /// The user closed the embedded sign-in window without completing sign-in.
    Cancelled,
    /// The user chose "Use browser instead" while the embedded window was open;
    /// the pending OOB state must remain active for the browser paste flow.
    SwitchedToBrowser,
    /// The embedded sign-in attempt timed out before a code was captured.
    TimedOut,
    /// Embedded capture is unavailable on this platform or failed to initialize.
    Unavailable(String),
}

fn is_oob_redirect_uri(uri: &str) -> bool {
    let Some(prefix) = uri.get(..OAUTH_OOB_REDIRECT_URI.len()) else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case(OAUTH_OOB_REDIRECT_URI) {
        return false;
    }
    matches!(
        uri.as_bytes().get(OAUTH_OOB_REDIRECT_URI.len()),
        None | Some(b'?') | Some(b'#') | Some(b'/')
    )
}

/// Capture way (c): parse a loopback authorization code from a
/// `http://127.0.0.1:<port>/?code=...&state=...` (or `localhost`) redirect.
/// Returns `None` when `uri` is not the expected loopback redirect (normal
/// navigation). Google Desktop clients accept any loopback port, so the
/// embedded WebView capture only needs to watch this one address.
pub fn parse_loopback_redirect_code(
    uri: &str,
    expected_redirect: &str,
    expected_state: Option<&str>,
) -> Option<std::result::Result<String, String>> {
    let parsed = url::Url::parse(uri.trim()).ok()?;
    let expected = url::Url::parse(expected_redirect.trim()).ok()?;
    let same_endpoint = parsed.scheme() == expected.scheme()
        && parsed.host_str() == expected.host_str()
        && parsed.port_or_known_default() == expected.port_or_known_default()
        && parsed.path() == expected.path();
    if !same_endpoint {
        return None;
    }
    let mut code = None;
    let mut state = None;
    let mut error = None;
    let mut error_description = None;
    for (key, value) in parsed.query_pairs() {
        match key.as_ref() {
            "code" if code.is_none() => code = Some(value.into_owned()),
            "state" if state.is_none() => state = Some(value.into_owned()),
            "error" if error.is_none() => error = Some(value.into_owned()),
            "error_description" if error_description.is_none() => {
                error_description = Some(value.into_owned())
            }
            _ => {}
        }
    }
    if let Some(err) = error {
        return Some(Err(format!(
            "sign-in failed: {}",
            error_description.unwrap_or(err)
        )));
    }
    if let (Some(expected), Some(returned)) = (expected_state, state.as_deref())
        && returned != expected
    {
        return Some(Err("oauth state mismatch".into()));
    }
    if let Some(extracted) = code
        && !extracted.trim().is_empty()
    {
        return Some(Ok(extracted.trim().to_owned()));
    }
    Some(Err("the loopback redirect did not contain an authorization code".into()))
}

/// Dispatch: OOB `urn:ietf:wg:oauth:2.0:oob` first, then the expected
/// loopback redirect. `expected_redirect` is `None` for pure OOB rounds.
pub fn parse_embedded_redirect_code(
    uri: &str,
    expected_state: Option<&str>,
    expected_redirect: Option<&str>,
) -> Option<std::result::Result<String, String>> {
    if let Some(res) = parse_oob_redirect_code(uri, expected_state) {
        return Some(res);
    }
    expected_redirect.and_then(|redirect| parse_loopback_redirect_code(uri, redirect, expected_state))
}

fn is_oauth_code_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~')
}

fn looks_like_oauth_code(token: &str) -> bool {
    let trimmed = token.trim();
    if trimmed.len() < 16 || !trimmed.bytes().all(is_oauth_code_char) {
        return false;
    }
    let has_alpha = trimmed.bytes().any(|b| b.is_ascii_alphabetic());
    let has_digit_or_sep = trimmed
        .bytes()
        .any(|b| b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'));
    has_alpha && has_digit_or_sep
}

/// Capture way (a): parse an OOB authorization code from a
/// `urn:ietf:wg:oauth:2.0:oob?code=...&state=...` redirect URI.
///
/// Returns `None` when `uri` is not an OOB redirect URI (normal navigation).
/// Returns `Some(Ok(code))` when a valid code is extracted, or `Some(Err(...))`
/// when the OOB redirect carries an OAuth error, state mismatch, or missing code.
pub fn parse_oob_redirect_code(
    uri: &str,
    expected_state: Option<&str>,
) -> Option<std::result::Result<String, String>> {
    let trimmed = uri.trim();
    if !is_oob_redirect_uri(trimmed) {
        return None;
    }
    let parsed = match url::Url::parse(trimmed) {
        Ok(url) => url,
        Err(_) => return Some(Err("malformed OOB redirect URI".into())),
    };

    let mut code = None;
    let mut state = None;
    let mut error = None;
    let mut error_description = None;

    for (key, value) in parsed.query_pairs() {
        match key.as_ref() {
            "code" if code.is_none() => code = Some(value.into_owned()),
            "state" if state.is_none() => state = Some(value.into_owned()),
            "error" if error.is_none() => error = Some(value.into_owned()),
            "error_description" if error_description.is_none() => {
                error_description = Some(value.into_owned())
            }
            _ => {}
        }
    }

    if code.is_none()
        && error.is_none()
        && let Some(fragment) = parsed.fragment()
    {
        for (key, value) in url::form_urlencoded::parse(fragment.as_bytes()) {
            match key.as_ref() {
                "code" if code.is_none() => code = Some(value.into_owned()),
                "state" if state.is_none() => state = Some(value.into_owned()),
                "error" if error.is_none() => error = Some(value.into_owned()),
                "error_description" if error_description.is_none() => {
                    error_description = Some(value.into_owned())
                }
                _ => {}
            }
        }
    }

    if let Some(err) = error {
        let detail = error_description.unwrap_or(err);
        return Some(Err(format!("sign-in failed: {detail}")));
    }
    if let (Some(expected), Some(returned)) = (expected_state, state.as_deref())
        && returned != expected
    {
        return Some(Err("oauth state mismatch".into()));
    }
    if let Some(extracted) = code {
        let cleaned = extracted.trim();
        if !cleaned.is_empty() {
            return Some(Ok(cleaned.to_owned()));
        }
    }
    Some(Err(
        "the OOB redirect did not contain an authorization code".into(),
    ))
}

/// Capture way (b): extract an OOB authorization code from rendered page text
/// (such as a `Success code=...` title, an embedded `urn:ietf:wg:oauth:2.0:oob?...`
/// address, or a rendered code page instructing the user to copy the code).
pub fn parse_oob_page_text(text: &str, expected_state: Option<&str>) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1. Embedded `urn:ietf:wg:oauth:2.0:oob?...` anywhere in the text.
    let lower = trimmed.to_ascii_lowercase();
    let needle = "urn:ietf:wg:oauth:2.0:oob?";
    if let Some(start) = lower.find(needle) {
        let candidate_slice = &trimmed[start..];
        let end = candidate_slice
            .find(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | ')' | ']'))
            .unwrap_or(candidate_slice.len());
        if let Some(Ok(code)) = parse_oob_redirect_code(&candidate_slice[..end], expected_state) {
            return Some(code);
        }
    }

    // 2. Explicit `code=<value>` (e.g., `Success code=0.A...&state=...`).
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find("code=") {
        let idx = search_from + rel;
        let boundary_ok = idx == 0
            || !lower.as_bytes()[idx - 1].is_ascii_alphanumeric()
                && lower.as_bytes()[idx - 1] != b'_';
        let value_start = idx + "code=".len();
        search_from = value_start;
        if !boundary_ok {
            continue;
        }
        let rest = &trimmed[value_start..];
        let raw_end = rest
            .find(|ch: char| ch.is_whitespace() || matches!(ch, '&' | '#' | '"' | '\'' | '<' | '>'))
            .unwrap_or(rest.len());
        let raw_val = &rest[..raw_end];
        let decoded = percent_encoding::percent_decode_str(raw_val)
            .decode_utf8()
            .ok()
            .map(|cow| cow.into_owned())
            .unwrap_or_else(|| raw_val.to_owned());

        // If `state=...` follows on the same query/line, check it against expected_state.
        if let Some(expected) = expected_state
            && let Some(after) = rest.get(raw_end..)
            && let Some(state_pos) = after.to_ascii_lowercase().find("state=")
        {
            let state_rest = &after[state_pos + "state=".len()..];
            let state_end = state_rest
                .find(|ch: char| {
                    ch.is_whitespace() || matches!(ch, '&' | '#' | '"' | '\'' | '<' | '>')
                })
                .unwrap_or(state_rest.len());
            let returned_state = percent_encoding::percent_decode_str(&state_rest[..state_end])
                .decode_utf8()
                .ok();
            if returned_state.as_deref() != Some(expected) {
                continue;
            }
        }

        if looks_like_oauth_code(&decoded) {
            return Some(decoded);
        }
    }

    // 3. Labeled code page text (e.g., "Authorization code: <token>" or
    // "Copy this code..." followed by a standalone token line).
    let has_code_prompt = lower.contains("authorization code")
        || lower.contains("copy this code")
        || lower.contains("copy the code")
        || lower.contains("paste this code")
        || lower.contains("sign-in code");
    if has_code_prompt {
        for line in trimmed.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if looks_like_oauth_code(line) {
                return Some(line.to_owned());
            }
            if let Some((_, rhs)) = line.split_once(':') {
                let candidate = rhs.trim().trim_matches(|ch| matches!(ch, '"' | '\'' | '`'));
                if looks_like_oauth_code(candidate) {
                    return Some(candidate.to_owned());
                }
            }
        }
    }

    None
}

/// Whether `url` is one of Microsoft's own code pages over HTTPS. The
/// page-text fallback reads free-form body and title text, so it is only
/// trusted on these hosts; a federated IdP's own pages could otherwise put a
/// lookalike token into the capture. Navigation itself is NOT host-restricted
/// (federated tenants redirect sign-in to their own IdP); the `state` check
/// and the PKCE verifier are what bind an accepted code to the round.
pub fn is_microsoft_code_page(url: &str) -> bool {
    match url::Url::parse(url.trim()) {
        Ok(parsed) => {
            parsed.scheme() == "https"
                && matches!(
                    parsed.host_str(),
                    Some("login.microsoftonline.com")
                        | Some("login.microsoft.com")
                        | Some("login.live.com")
                )
        }
        Err(_) => false,
    }
}

/// Inspect a DOM snapshot (current URL, document title, dedicated code/input
/// fields, and body text) in priority order to extract an OOB authorization code.
pub fn parse_oob_dom_payload(
    url: &str,
    title: &str,
    fields: &[String],
    body: &str,
    expected_state: Option<&str>,
) -> Option<std::result::Result<String, String>> {
    if let Some(res) = parse_oob_redirect_code(url, expected_state) {
        return Some(res);
    }
    let microsoft_page = is_microsoft_code_page(url);
    if microsoft_page
        && let Some(code) = parse_oob_page_text(title, expected_state)
    {
        return Some(Ok(code));
    }
    for field in fields {
        if let Some(res) = parse_oob_redirect_code(field, expected_state) {
            return Some(res);
        }
        if let Some(code) = parse_oob_page_text(field, expected_state) {
            return Some(Ok(code));
        }
        let trimmed = field.trim();
        if trimmed.len() >= 20 && looks_like_oauth_code(trimmed) {
            return Some(Ok(trimmed.to_owned()));
        }
    }
    if microsoft_page
        && let Some(code) = parse_oob_page_text(body, expected_state)
    {
        return Some(Ok(code));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_code_from_urn_redirect_query_string() {
        let uri = "urn:ietf:wg:oauth:2.0:oob?code=0.AXEA_test-code.1234567890&state=expected-state";
        let parsed = parse_oob_redirect_code(uri, Some("expected-state"));
        assert_eq!(parsed, Some(Ok("0.AXEA_test-code.1234567890".to_owned())));
    }

    #[test]
    fn ignores_non_oob_navigation_urls() {
        let uri = "https://login.microsoftonline.com/common/oauth2/v2.0/authorize?code=ignoreme";
        assert_eq!(parse_oob_redirect_code(uri, Some("s")), None);
    }

    #[test]
    fn rejects_urn_redirect_with_mismatched_state_or_oauth_error() {
        let bad_state = "urn:ietf:wg:oauth:2.0:oob?code=0.AXEA_test-code.1234567890&state=wrong";
        assert!(matches!(
            parse_oob_redirect_code(bad_state, Some("expected")),
            Some(Err(msg)) if msg.contains("state mismatch")
        ));

        let err_uri =
            "urn:ietf:wg:oauth:2.0:oob?error=access_denied&error_description=User+declined";
        assert!(matches!(
            parse_oob_redirect_code(err_uri, Some("expected")),
            Some(Err(msg)) if msg.contains("User declined")
        ));
    }

    #[test]
    fn parses_code_from_rendered_code_page_text_samples() {
        // Sample 1: OOB title / query-style code line
        let title_sample = "Success code=0.AXEA_rendered-title-code.987654&state=st1";
        assert_eq!(
            parse_oob_page_text(title_sample, Some("st1")),
            Some("0.AXEA_rendered-title-code.987654".to_owned())
        );

        // Sample 2: Rendered prose page with standalone authorization code line
        let prose_sample = "You have signed in.\nCopy this code and paste it into your application:\n\n0.AXEA_prose-page-code-1234567890\n";
        assert_eq!(
            parse_oob_page_text(prose_sample, None),
            Some("0.AXEA_prose-page-code-1234567890".to_owned())
        );

        // Sample 3: Embedded urn redirect printed in page text
        let embedded_urn =
            "Redirect failed: urn:ietf:wg:oauth:2.0:oob?code=0.AXEA_embedded-urn-12345&state=s2";
        assert_eq!(
            parse_oob_page_text(embedded_urn, Some("s2")),
            Some("0.AXEA_embedded-urn-12345".to_owned())
        );

        // Normal login page text must not false-positive
        let normal_login = "Sign in to your Microsoft account\nEnter your email, phone, or Skype.";
        assert_eq!(parse_oob_page_text(normal_login, None), None);
    }

    #[test]
    fn dom_payload_prefers_url_then_title_then_fields_then_body() {
        let fields = vec!["0.AXEA_field-code-1234567890".to_owned()];
        let from_field = parse_oob_dom_payload(
            "https://login.microsoftonline.com/common/oauth2/nativeclient",
            "Sign in",
            &fields,
            "Please wait",
            None,
        );
        assert_eq!(from_field, Some(Ok("0.AXEA_field-code-1234567890".to_owned())));
    }

    #[test]
    fn body_and_title_text_are_gated_to_microsoft_code_pages() {
        let body = "You have signed in.\nCopy this code and paste it into your application:\n\n0.AXEA_gated-body-code-1234567890\n";
        // Federated IdP page: same prose, different host -> body text is not
        // trusted for capture.
        let federated = parse_oob_dom_payload(
            "https://login.drexel.edu/idp/profile/sso",
            "Drexel Login",
            &[],
            body,
            Some("st"),
        );
        assert_eq!(federated, None);
        // Microsoft code page: same prose -> captured.
        let microsoft = parse_oob_dom_payload(
            "https://login.microsoftonline.com/common/oauth2/nativeclient",
            "Sign in",
            &[],
            body,
            Some("st"),
        );
        assert_eq!(
            microsoft,
            Some(Ok("0.AXEA_gated-body-code-1234567890".to_owned()))
        );
    }

    #[test]
    fn loopback_capture_accepts_only_the_expected_redirect_and_state() {
        let redirect = "http://127.0.0.1:53843/";
        assert_eq!(
            parse_loopback_redirect_code(
                "http://127.0.0.1:53843/?code=4/0AX4F_fake&state=st1",
                redirect,
                Some("st1")
            ),
            Some(Ok("4/0AX4F_fake".to_owned()))
        );
        // Normal navigation and a foreign port are not captures.
        assert_eq!(
            parse_loopback_redirect_code("https://accounts.google.com/signin", redirect, Some("st1")),
            None
        );
        assert_eq!(
            parse_loopback_redirect_code("http://127.0.0.1:9999/?code=x&state=st1", redirect, Some("st1")),
            None
        );
        assert!(matches!(
            parse_loopback_redirect_code("http://127.0.0.1:53843/?code=x&state=wrong", redirect, Some("st1")),
            Some(Err(msg)) if msg.contains("state mismatch")
        ));
        // Embedded dispatcher falls back to loopback when not OOB.
        assert_eq!(
            parse_embedded_redirect_code(
                "http://localhost:53843/?code=4/0AX4F_localhost&state=st1",
                Some("st1"),
                Some("http://localhost:53843/")
            ),
            Some(Ok("4/0AX4F_localhost".to_owned()))
        );
    }

    #[test]
    fn redirect_and_field_capture_ignore_the_page_host() {
        let fields = vec!["0.AXEA_host-agnostic-field-1234567890".to_owned()];
        let from_field = parse_oob_dom_payload(
            "https://login.drexel.edu/idp/profile/sso",
            "Drexel Login",
            &fields,
            "Please wait",
            Some("st"),
        );
        assert_eq!(
            from_field,
            Some(Ok("0.AXEA_host-agnostic-field-1234567890".to_owned()))
        );

        let from_urn = parse_oob_dom_payload(
            "urn:ietf:wg:oauth:2.0:oob?code=0.AXEA_host-agnostic-urn-12345&state=st",
            "Sign in",
            &[],
            "Please wait",
            Some("st"),
        );
        assert_eq!(
            from_urn,
            Some(Ok("0.AXEA_host-agnostic-urn-12345".to_owned()))
        );
    }
}

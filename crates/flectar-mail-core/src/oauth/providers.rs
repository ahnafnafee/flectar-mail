use crate::error::{CoreError, Result};
use crate::models::{MailProtocol, Provider};

/// Reading, changing and sending a Google account's mail.
pub(crate) const GMAIL_SCOPE: &str = "https://mail.google.com/";

/// Incremental-consent scope for Google Calendar (CalDAV access). Not in
/// the default GOOGLE scopes: mail-only accounts should not be asked for it.
pub const GOOGLE_CALENDAR_SCOPE: &str = "https://www.googleapis.com/auth/calendar";

/// Incremental-consent scope for Google Contacts (CardDAV access), asked for
/// only when the account connects its contacts, as the calendar's is.
pub const GOOGLE_CONTACTS_SCOPE: &str = "https://www.googleapis.com/auth/carddav";

/// Incremental-consent scope (Microsoft Graph) for creating Teams meetings.
/// Kept out of the default MICROSOFT scopes: those all target
/// `outlook.office.com`, and Microsoft issues a single-resource access token,
/// so mixing a `graph.microsoft.com` scope into the mail token would break the
/// IMAP/SMTP audience. It is consented separately and redeemed for its own
/// Graph-audience token (see `TokenProvider::access_token_for_scope`).
pub const MS_ONLINE_MEETINGS_SCOPE: &str = "https://graph.microsoft.com/OnlineMeetings.ReadWrite";

/// Incremental-consent scope (Microsoft Graph) for writing events into the
/// user's Outlook / Microsoft 365 calendar, so events created in the app show
/// up in Outlook and Teams. Same single-resource caveat as the meetings scope.
pub const MS_CALENDARS_SCOPE: &str = "https://graph.microsoft.com/Calendars.ReadWrite";
/// Delegated personal contacts. Only requested when connecting Outlook contacts.
pub const MS_CONTACTS_SCOPE: &str = "https://graph.microsoft.com/Contacts.ReadWrite";
/// Read-only directory lookup, independent of mail and personal contacts.
pub const MS_DIRECTORY_SCOPE: &str = "https://graph.microsoft.com/User.ReadBasic.All";
/// Reading and changing a Microsoft mailbox's settings, such as its automatic
/// replies (#239). It needs no admin consent and works for personal accounts.
pub const MS_MAILBOX_SETTINGS_SCOPE: &str = "https://graph.microsoft.com/MailboxSettings.ReadWrite";
/// Reading a Microsoft mailbox's folders, but not its mail, so that inbox
/// rules can file mail into them (#238). It needs no admin consent and works
/// for personal accounts.
pub const MS_MAIL_READ_BASIC_SCOPE: &str = "https://graph.microsoft.com/Mail.ReadBasic";
/// Reading Microsoft mail through Graph.
pub const MS_MAIL_READ_SCOPE: &str = "https://graph.microsoft.com/Mail.Read";
/// Sending Microsoft mail through Graph.
pub const MS_MAIL_SEND_SCOPE: &str = "https://graph.microsoft.com/Mail.Send";
/// Resource-default Microsoft Graph scope used with the Outlook Graph OOB flow.
pub const MS_GRAPH_DEFAULT_SCOPE: &str = "https://graph.microsoft.com/.default";
/// Built-in default OAuth client ID for Microsoft 365 (Outlook Graph) OOB sign-in.
///
/// This constant is a value, not a hardcoded architectural requirement:
/// `resolve_outlook_graph_credentials` checks an account's stored
/// `OAuthCredentialBundle` first, then the Microsoft client ID configured in
/// Settings (an overridden setting always wins, while an empty setting falls
/// back to this default).
///
/// Product note: this value is Microsoft's first-party Office public client ID,
/// which works with `urn:ietf:wg:oauth:2.0:oob` and `https://graph.microsoft.com/.default`
/// on locked-down tenants without requiring tenant-admin approval or a consent
/// prompt. Relying on a first-party client ID carries product/policy trade-offs
/// compared to a dedicated app registration; the alternative product position
/// (Flectar Mail's own Entra app registration plus tenant-admin approval)
/// remains available by changing this constant alone.
pub const OUTLOOK_GRAPH_DEFAULT_CLIENT_ID: &str = "d3590ed6-52b3-4102-aeff-aad2292ab01c";
/// Built-in default OAuth client ID for the Microsoft loopback (IMAP/SMTP)
/// embedded-WebView flow. Reverse-engineered from Thunderbird's
/// `OAuth2Providers.sys.mjs` (`login.microsoftonline.com`, public client,
/// no PKCE, `http://localhost` redirect). Verified live 2026-12-24: the
/// authorize URL reaches the Microsoft sign-in page (no `invalid_client`).
/// Unlike Google, Microsoft has not retired the loopback/OOB trick, so the
/// embedded capture host only needs to watch `http://localhost:<port>/`.
pub const MICROSOFT_LOOPBACK_DEFAULT_CLIENT_ID: &str = "9e5f94bc-e8a4-4e73-b8be-63364c29d753";
/// Built-in default OAuth client pair for Gmail's embedded-WebView flow.
/// Reverse-engineered from Thunderbird's `OAuth2Providers.sys.mjs`
/// (`accounts.google.com`, Desktop type, `usePKCE: true`). Verified live
/// 2026-12-24: `http://127.0.0.1:<port>/` and `http://localhost:<port>/`
/// reach the Google sign-in page and the token endpoint returns
/// `invalid_grant` for a fake code (pair accepted). Google kills OOB for
/// this client (`"The out-of-band (OOB) flow has been blocked"`), so Gmail
/// must use loopback capture, never OOB.
pub const GMAIL_THUNDERBIRD_DESKTOP_CLIENT_ID: &str =
    "406964657835-aq8lmia8j95dhl1a2bvharmfk3t1hgqj.apps.googleusercontent.com";
pub const GMAIL_THUNDERBIRD_DESKTOP_CLIENT_SECRET: &str = "kSmqreRr0qwBWJgbf5Y-PjSU";
/// What putting rules in a Microsoft mailbox needs: its inbox rules live in
/// its settings, and the folders they file mail into are looked up by name.
pub const MS_RULES_SCOPES: [&str; 2] = [MS_MAILBOX_SETTINGS_SCOPE, MS_MAIL_READ_BASIC_SCOPE];

/// Incremental-consent scope for Google Drive, to send large files by link. It reaches only
/// files the app made, and Google counts it as non-sensitive.
pub const GOOGLE_DRIVE_FILE_SCOPE: &str = "https://www.googleapis.com/auth/drive.file";
/// Changing Gmail settings such as the vacation responder, for automatic
/// replies (#239), and its filters, for rules (#238). Reading them needs only
/// the mail scope.
pub const GMAIL_SETTINGS_SCOPE: &str = "https://www.googleapis.com/auth/gmail.settings.basic";

/// Incremental-consent scope (Microsoft Graph) for OneDrive, to send large files by link.
/// Same single-resource caveat as the meetings scope.
pub const MS_FILES_SCOPE: &str = "https://graph.microsoft.com/Files.ReadWrite";
use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

pub struct OAuthProviderConfig {
    pub auth_url: &'static str,
    pub token_url: &'static str,
    pub scopes: &'static [&'static str],
    /// Build-time environment variable names for the bundled desktop app.
    pub client_id_env: &'static str,
    pub client_secret_env: &'static str,
}

pub const GOOGLE: OAuthProviderConfig = OAuthProviderConfig {
    auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
    token_url: "https://oauth2.googleapis.com/token",
    // Gmail's permanent-delete endpoint requires the full mail scope. Existing
    // gmail.modify grants must be reauthorized before deletion can succeed.
    scopes: &[GMAIL_SCOPE, "openid", "email", "profile"],
    client_id_env: "FLECTAR_GOOGLE_DESKTOP_CLIENT_ID",
    client_secret_env: "FLECTAR_GOOGLE_DESKTOP_CLIENT_SECRET",
};

pub const MICROSOFT: OAuthProviderConfig = OAuthProviderConfig {
    auth_url: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
    token_url: "https://login.microsoftonline.com/common/oauth2/v2.0/token",
    scopes: &[
        "https://outlook.office.com/IMAP.AccessAsUser.All",
        "https://outlook.office.com/SMTP.Send",
        "offline_access",
        "openid",
        "profile",
        "email",
    ],
    client_id_env: "FLECTAR_MICROSOFT_DESKTOP_CLIENT_ID",
    // Entra public desktop clients use PKCE and never have a client secret.
    client_secret_env: "",
};

pub(crate) const MS_MAIL_WRITE_SCOPE: &str = "https://graph.microsoft.com/Mail.ReadWrite";

/// A separate mail audience for Graph. Never request Exchange protocol
/// scopes when adding or renewing a Graph mailbox, including when asking
/// for additional permissions (calendar, rules, OneDrive).
pub(crate) const GRAPH_MAIL: OAuthProviderConfig = OAuthProviderConfig {
    scopes: &[
        MS_MAIL_WRITE_SCOPE,
        MS_MAIL_SEND_SCOPE,
        "offline_access",
        "openid",
        "profile",
        "email",
    ],
    ..MICROSOFT
};

/// Requested incrementally when adding a shared mailbox. A separate token
/// keeps a normal /me session independent of shared mailbox grants.
pub(crate) const MS_SHARED_SCOPES: [&str; 2] = [
    "https://graph.microsoft.com/Mail.ReadWrite.Shared",
    "https://graph.microsoft.com/Mail.Send.Shared",
];
pub(super) const GRAPH_SHARED: OAuthProviderConfig = OAuthProviderConfig {
    scopes: &[MS_SHARED_SCOPES[0], MS_SHARED_SCOPES[1], "offline_access"],
    ..MICROSOFT
};

pub(crate) fn for_mail(
    provider: Provider,
    protocol: MailProtocol,
) -> Option<&'static OAuthProviderConfig> {
    match (provider, protocol) {
        (Provider::Microsoft, MailProtocol::Graph) => Some(&GRAPH_MAIL),
        (Provider::Microsoft, MailProtocol::Imap) => Some(&MICROSOFT),
        (Provider::Gmail, MailProtocol::Gmail) => Some(&GOOGLE),
        _ => None,
    }
}

pub fn for_provider(p: Provider) -> Option<&'static OAuthProviderConfig> {
    match p {
        Provider::Gmail => Some(&GOOGLE),
        Provider::Microsoft => Some(&MICROSOFT),
        Provider::Generic => None,
    }
}

/// Validate local syntax, not the existence or consent status of a provider
/// registration. Microsoft application IDs are non-nil, hyphenated GUIDs.
pub fn validate_client_id(provider: Provider, client_id: &str) -> Result<()> {
    let id = client_id.trim();
    let valid = match provider {
        Provider::Microsoft => {
            let bytes = id.as_bytes();
            bytes.len() == 36
                && bytes.iter().enumerate().all(|(index, byte)| {
                    if matches!(index, 8 | 13 | 18 | 23) {
                        *byte == b'-'
                    } else {
                        byte.is_ascii_hexdigit()
                    }
                })
                && id != "00000000-0000-0000-0000-000000000000"
        }
        // Google client IDs are opaque. Reject our former build placeholder
        // without imposing an undocumented format on existing registrations.
        Provider::Gmail => {
            !id.is_empty()
                && !id.eq_ignore_ascii_case("test.apps.googleusercontent.com")
                && !id.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        }
        Provider::Generic => false,
    };
    if valid {
        Ok(())
    } else {
        Err(CoreError::Auth(match provider {
            Provider::Microsoft => "Enter the Microsoft Application (client) ID from your app registration in Sign-in settings; it must be a nonzero GUID, not a placeholder.".into(),
            Provider::Gmail => "Enter your Google OAuth client ID in Sign-in settings; a test placeholder cannot be used for sign-in.".into(),
            Provider::Generic => "provider does not use oauth".into(),
        }))
    }
}

pub(crate) fn validate_custom_client_id(provider: Provider, client_id: &str) -> Result<()> {
    if client_id.trim().is_empty() {
        // Clearing a custom registration restores the bundled default.
        Ok(())
    } else {
        validate_client_id(provider, client_id)
    }
}

fn checked_credentials(
    provider: Provider,
    client_id: &str,
    client_secret: Option<&str>,
) -> Result<(String, Option<String>)> {
    validate_client_id(provider, client_id)?;
    let secret = client_secret
        .filter(|_| provider == Provider::Gmail)
        .map(str::trim)
        .filter(|secret| !secret.is_empty())
        .map(str::to_owned);
    // OpenHarmony uses Google's desktop client, and its token endpoint needs
    // the paired secret. Android's installed-app client has none.
    #[cfg(open_harmony)]
    if provider == Provider::Gmail && secret.is_none() {
        return Err(CoreError::Auth(
            "Google sign-in on OpenHarmony needs the desktop client secret; add it in Sign-in settings."
                .into(),
        ));
    }
    Ok((client_id.trim().to_owned(), secret))
}

/// Client credentials the user entered in Settings. Refreshed on startup and
/// whenever settings change. An explicit user registration overrides the app
/// registration bundled by the build.
type ConfiguredCredentials = HashMap<Provider, (String, Option<String>)>;

fn configured() -> &'static RwLock<ConfiguredCredentials> {
    static MAP: OnceLock<RwLock<ConfiguredCredentials>> = OnceLock::new();
    MAP.get_or_init(Default::default)
}

pub fn set_configured(provider: Provider, client_id: &str, client_secret: &str) {
    // The map contains independent credential values and has no multi-field
    // transactional invariant. If an unrelated caller panics while holding
    // the lock, recovering its contents is safer than turning every future
    // account setup into another process panic.
    let mut map = configured()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let id = client_id.trim();
    if id.is_empty() {
        map.remove(&provider);
    } else {
        let secret = (provider == Provider::Gmail)
            .then(|| client_secret.trim())
            .filter(|secret| !secret.is_empty())
            .map(str::to_owned);
        map.insert(provider, (id.to_string(), secret));
    }
}

/// Only an explicit Settings override opts a self-signed Android build into
/// browser consent. Bundled mobile IDs belong to the platform sign-in flow.
pub fn google_desktop_override() -> bool {
    configured()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains_key(&Provider::Gmail)
}

fn bundled_credentials(provider: Provider) -> Option<(String, Option<String>)> {
    // build.rs fills these from the mobile platform's own registrations.
    #[cfg(mobile)]
    let (client_id, client_secret) = match provider {
        // OpenHarmony signs in through Google's desktop client, whose token
        // endpoint needs its secret; Android's installed-app client has none.
        Provider::Gmail => (
            option_env!("FLECTAR_MOBILE_GOOGLE_CLIENT_ID"),
            option_env!("FLECTAR_MOBILE_GOOGLE_CLIENT_SECRET"),
        ),
        Provider::Microsoft => (option_env!("FLECTAR_MOBILE_MICROSOFT_CLIENT_ID"), None),
        Provider::Generic => return None,
    };
    #[cfg(desktop)]
    let (client_id, client_secret) = match provider {
        Provider::Gmail => (
            option_env!("FLECTAR_GOOGLE_DESKTOP_CLIENT_ID"),
            option_env!("FLECTAR_GOOGLE_DESKTOP_CLIENT_SECRET"),
        ),
        Provider::Microsoft => (option_env!("FLECTAR_MICROSOFT_DESKTOP_CLIENT_ID"), None),
        Provider::Generic => return None,
    };
    // Invalid build-time defaults must not enable the sign-in buttons. Runtime
    // or user configuration may still provide a real registration.
    checked_credentials(provider, client_id?, client_secret).ok()
}

/// The custom-scheme redirect of a Google iOS OAuth client: its client ID
/// reversed into a URL scheme, as Google's own iOS libraries use.
pub fn google_reversed_client_id_redirect(client_id: &str) -> Result<String> {
    client_id
        .trim()
        .strip_suffix(".apps.googleusercontent.com")
        .filter(|id| {
            !id.is_empty()
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
        .map(|id| format!("com.googleusercontent.apps.{id}:/oauth2redirect"))
        .ok_or_else(|| {
            CoreError::Auth(
                "Google sign-in here needs an iOS OAuth client ID ending in .apps.googleusercontent.com"
                    .into(),
            )
        })
}

pub fn has_bundled_credentials(provider: Provider) -> bool {
    bundled_credentials(provider).is_some()
}

/// Whether the registration in use is the one the build bundled, rather than
/// one entered in Settings or the environment. A platform may need a
/// different redirect for its own registration, such as OpenHarmony's
/// custom-scheme Outlook callback.
pub fn uses_bundled_credentials(provider: Provider) -> bool {
    let Some((bundled, _)) = bundled_credentials(provider) else {
        return false;
    };
    resolve_credentials(provider).is_ok_and(|(client_id, _)| client_id == bundled)
}

/// An app registration at Microsoft for the test on this thread, until it is
/// dropped. The configured ones count for the whole process, and every core that
/// starts sets them.
#[cfg(test)]
pub(crate) struct TestRegistration;

#[cfg(test)]
thread_local! {
    static TEST_REGISTRATION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
impl TestRegistration {
    pub(crate) fn new() -> Self {
        TEST_REGISTRATION.set(true);
        Self
    }
}

#[cfg(test)]
impl Drop for TestRegistration {
    fn drop(&mut self) {
        TEST_REGISTRATION.set(false);
    }
}

/// Resolve the OAuth registration used for a new authorization or token
/// refresh. User-entered settings win, followed by credentials compiled into
/// the application, followed by the documented Flectar Mail runtime variables.
pub fn resolve_credentials(provider: Provider) -> Result<(String, Option<String>)> {
    for_provider(provider).ok_or_else(|| CoreError::Auth("provider does not use oauth".into()))?;
    #[cfg(test)]
    if provider == Provider::Microsoft && TEST_REGISTRATION.get() {
        return Ok(("22222222-3333-4444-8555-666666666666".into(), None));
    }
    if let Some(entry) = configured()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&provider)
    {
        // An invalid saved override must not silently switch registrations.
        return checked_credentials(provider, &entry.0, entry.1.as_deref());
    }
    if let Some(entry) = bundled_credentials(provider) {
        return Ok(entry);
    }

    let (client_id_env, client_secret_env) = match provider {
        Provider::Gmail => (
            "FLECTAR_MAIL_GOOGLE_CLIENT_ID",
            Some("FLECTAR_MAIL_GOOGLE_CLIENT_SECRET"),
        ),
        Provider::Microsoft => ("FLECTAR_MAIL_MS_CLIENT_ID", None),
        Provider::Generic => {
            return Err(CoreError::Auth("provider does not use oauth".into()));
        }
    };
    if let Some(id) = std::env::var(client_id_env)
        .ok()
        .filter(|id| !id.trim().is_empty())
    {
        let secret = client_secret_env
            .and_then(|name| std::env::var(name).ok())
            .filter(|secret| !secret.trim().is_empty());
        return checked_credentials(provider, &id, secret.as_deref());
    }
    Err(CoreError::Auth(format!(
        "no app keys for {} on this device: add them under OAuth app credentials in Settings → Accounts, or build with {}",
        provider.as_str(),
        bundled_client_id_env(provider)
    )))
}

/// Resolve the OAuth registration `(client_id, client_secret)` for an Outlook
/// Graph OOB connect or reconnect in strict order:
/// 1. The account's stored `OAuthCredentialBundle`, when one exists.
/// 2. `OUTLOOK_GRAPH_DEFAULT_CLIENT_ID` (public client, no secret).
///
/// The Microsoft client ID configured in Settings deliberately does NOT
/// participate: that field steers the IMAP/SMTP Microsoft flow, and letting
/// it win here sent Drexel's oob round to a third-party registration the
/// tenant has not approved ("Need admin approval" for Thunderbird) instead
/// of the first-party client the tenant preauthorizes.
pub fn resolve_outlook_graph_credentials(
    bundle_registration: Option<(&str, Option<&str>)>,
) -> Result<(String, Option<String>)> {
    if let Some((client_id, client_secret)) = bundle_registration {
        return checked_credentials(Provider::Microsoft, client_id, client_secret);
    }
    checked_credentials(Provider::Microsoft, OUTLOOK_GRAPH_DEFAULT_CLIENT_ID, None)
}

/// Resolve the OAuth registration for a Gmail embedded-WebView (loopback)
/// sign-in. Order: the account's stored bundle, then user-configured /
/// bundled Flectar registrations, then the reverse-engineered Thunderbird
/// Desktop pair (no portal registration needed). The Desktop pair is only a
/// fallback so existing Flectar registrations keep their audience.
pub fn resolve_gmail_embedded_credentials(
    bundle_registration: Option<(&str, Option<&str>)>,
) -> Result<(String, Option<String>)> {
    if let Some((client_id, client_secret)) = bundle_registration {
        return checked_credentials(Provider::Gmail, client_id, client_secret);
    }
    if let Ok(entry) = resolve_credentials(Provider::Gmail) {
        return Ok(entry);
    }
    checked_credentials(
        Provider::Gmail,
        GMAIL_THUNDERBIRD_DESKTOP_CLIENT_ID,
        Some(GMAIL_THUNDERBIRD_DESKTOP_CLIENT_SECRET),
    )
}

fn bundled_client_id_env(provider: Provider) -> &'static str {
    #[cfg(mobile)]
    return match provider {
        Provider::Gmail => env!("FLECTAR_MOBILE_GOOGLE_CLIENT_ID_SOURCE"),
        Provider::Microsoft => env!("FLECTAR_MOBILE_MICROSOFT_CLIENT_ID_SOURCE"),
        Provider::Generic => "",
    };
    #[cfg(desktop)]
    match provider {
        Provider::Gmail => GOOGLE.client_id_env,
        Provider::Microsoft => MICROSOFT.client_id_env,
        Provider::Generic => "",
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::oauth) static SETTINGS_TEST_LOCK: tokio::sync::Mutex<()> =
        tokio::sync::Mutex::const_new(());

    #[test]
    fn graph_mail_uses_only_delegated_mail_and_sign_in_scopes() {
        let graph = for_mail(Provider::Microsoft, MailProtocol::Graph).unwrap();
        assert_eq!(
            graph.scopes,
            [
                "https://graph.microsoft.com/Mail.ReadWrite",
                "https://graph.microsoft.com/Mail.Send",
                "offline_access",
                "openid",
                "profile",
                "email",
            ]
        );
        assert_eq!(
            for_mail(Provider::Microsoft, MailProtocol::Imap)
                .unwrap()
                .scopes,
            MICROSOFT.scopes
        );
        assert!(for_mail(Provider::Gmail, MailProtocol::Graph).is_none());
        assert!(for_mail(Provider::Generic, MailProtocol::Graph).is_none());
    }

    #[test]
    fn rejects_nil_and_malformed_microsoft_app_ids() {
        for id in [
            "",
            " ",
            "00000000-0000-0000-0000-000000000000",
            "00000000000000000000000000000000",
            "ms-id",
            "11111111-2222-4333-8444-55555555555z",
            "111111112222-4333-8444-555555555555",
            "{11111111-2222-4333-8444-555555555555}",
            "11111111-2222-4333-8444-555555555555?x=1",
        ] {
            assert!(
                validate_client_id(Provider::Microsoft, id).is_err(),
                "{id:?}"
            );
            assert!(checked_credentials(Provider::Microsoft, id, None).is_err());
        }
        for id in [
            "11111111-2222-4333-8444-555555555555",
            "ABCDEF01-2345-4678-9ABC-DEF012345678",
            "  abcdef01-2345-4678-9abc-def012345678  ",
        ] {
            let (actual, secret) =
                checked_credentials(Provider::Microsoft, id, Some("ignored")).unwrap();
            assert_eq!(actual, id.trim());
            assert!(secret.is_none());
        }
        assert!(validate_custom_client_id(Provider::Microsoft, "  ").is_ok());
    }

    #[test]
    fn google_ios_clients_redirect_to_their_reversed_client_id() {
        assert_eq!(
            google_reversed_client_id_redirect(" 1234-abc9.apps.googleusercontent.com ").unwrap(),
            "com.googleusercontent.apps.1234-abc9:/oauth2redirect"
        );
        // Anything else would not form a valid URL scheme.
        for id in [
            "",
            ".apps.googleusercontent.com",
            "1234-abc9",
            "1234 abc.apps.googleusercontent.com",
            "1234/abc.apps.googleusercontent.com",
            "1234_abc.apps.googleusercontent.com",
        ] {
            assert!(google_reversed_client_id_redirect(id).is_err(), "{id:?}");
        }
    }

    #[test]
    fn rejects_legacy_google_placeholder_and_preserves_opaque_ids() {
        for id in [
            "",
            "test.apps.googleusercontent.com",
            " TEST.apps.googleusercontent.com ",
            "id with spaces",
        ] {
            assert!(checked_credentials(Provider::Gmail, id, None).is_err());
        }
        assert_eq!(
            checked_credentials(Provider::Gmail, " custom-google-id ", Some(" secret ")).unwrap(),
            ("custom-google-id".into(), Some("secret".into()))
        );
    }

    #[cfg(open_harmony)]
    #[test]
    fn ohos_google_needs_the_desktop_client_secret() {
        assert!(checked_credentials(Provider::Gmail, "google-id", None).is_err());
        assert!(checked_credentials(Provider::Gmail, "google-id", Some("secret")).is_ok());
    }

    #[tokio::test]
    async fn resolve_uses_configured_values_and_clears() {
        const CHILD: &str = "FLECTAR_TEST_CONFIGURED_CREDENTIALS";
        if std::env::var_os(CHILD).is_none() {
            // The registration is process-wide, and every core that another
            // test starts sets it. So this runs in a process of its own.
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "oauth::providers::tests::resolve_uses_configured_values_and_clears",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{stdout}\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        // Explicit settings always win, including in a release build that has
        // an official registration compiled into it.
        set_configured(
            Provider::Microsoft,
            "  11111111-2222-4333-8444-555555555555  ",
            "",
        );
        let (id, secret) = resolve_credentials(Provider::Microsoft).unwrap();
        assert_eq!(id, "11111111-2222-4333-8444-555555555555");
        assert_eq!(secret, None);

        let result = super::super::flow::authorize(Provider::Microsoft, |url| {
            let url = url::Url::parse(&url).unwrap();
            let query: HashMap<_, _> = url.query_pairs().collect();
            assert_eq!(query["client_id"], id);
            assert_eq!(query["scope"], MICROSOFT.scopes.join(" "));
            assert_eq!(query["prompt"], "select_account");
            Err("test stopped before opening browser".into())
        })
        .await;
        assert!(matches!(result, Err(CoreError::Auth(message)) if message ==
            "could not open sign-in browser: test stopped before opening browser"));

        set_configured(
            Provider::Microsoft,
            "11111111-2222-4333-8444-555555555555",
            "  ignored-secret ",
        );
        let (_, secret) = resolve_credentials(Provider::Microsoft).unwrap();
        assert_eq!(secret, None);

        set_configured(Provider::Gmail, "google-id", "  s3cret ");
        assert!(google_desktop_override());
        let (_, secret) = resolve_credentials(Provider::Gmail).unwrap();
        assert_eq!(secret.as_deref(), Some("s3cret"));
        set_configured(Provider::Gmail, "", "");
        assert!(!google_desktop_override());

        // Even if a valid default is bundled, an invalid explicit override
        // cannot authorize under that default's different app registration.
        set_configured(
            Provider::Microsoft,
            "00000000-0000-0000-0000-000000000000",
            "",
        );
        assert!(resolve_credentials(Provider::Microsoft).is_err());

        // Empty id clears the custom registration. A bundled registration may
        // then become active, so only verify that the custom value is gone.
        set_configured(Provider::Microsoft, "", "whatever");
        assert_ne!(
            resolve_credentials(Provider::Microsoft)
                .ok()
                .map(|entry| entry.0),
            Some("11111111-2222-4333-8444-555555555555".to_owned())
        );
    }

    #[test]
    fn resolve_rejects_non_oauth_provider() {
        assert!(resolve_credentials(Provider::Generic).is_err());
    }

    #[tokio::test]
    async fn google_desktop_consent_preserves_mail_and_requests_calendar_and_contacts() {
        use crate::oauth::{flow::authorize_with_broker, redirect::LoopbackRedirectBroker};

        let _settings = SETTINGS_TEST_LOCK.lock().await;
        set_configured(Provider::Gmail, "desktop-client", "desktop-secret");
        let result = authorize_with_broker(
            Provider::Gmail,
            &[GOOGLE_CALENDAR_SCOPE, GOOGLE_CONTACTS_SCOPE],
            Some("owner@example.org"),
            std::sync::Arc::new(LoopbackRedirectBroker::default()),
            |url| {
                let url = url::Url::parse(&url).unwrap();
                let query: HashMap<_, _> = url.query_pairs().collect();
                assert_eq!(query["client_id"], "desktop-client");
                assert!(!query.contains_key("client_secret"));
                assert_eq!(query["login_hint"], "owner@example.org");
                assert_eq!(query["prompt"], "consent");
                assert_eq!(query["access_type"], "offline");
                assert_eq!(query["code_challenge_method"], "S256");
                assert!(query["redirect_uri"].starts_with("http://127.0.0.1:"));
                for scope in GOOGLE
                    .scopes
                    .iter()
                    .copied()
                    .chain([GOOGLE_CALENDAR_SCOPE, GOOGLE_CONTACTS_SCOPE])
                {
                    assert!(query["scope"].split_whitespace().any(|item| item == scope));
                }
                Err("test stopped before consent".into())
            },
        )
        .await;
        set_configured(Provider::Gmail, "", "");
        assert!(
            matches!(result, Err(CoreError::Auth(message)) if message.ends_with("test stopped before consent"))
        );
    }

    /// The checks Android uses to offer sign-in and to choose Outlook's flow.
    #[tokio::test]
    async fn embedded_sign_in_is_available_without_keys_and_user_keys_win() {
        let _settings = SETTINGS_TEST_LOCK.lock().await;
        set_configured(Provider::Gmail, "", "");
        set_configured(Provider::Microsoft, "", "");
        assert!(resolve_gmail_embedded_credentials(None).is_ok());
        assert!(resolve_outlook_graph_credentials(None).is_ok());

        let microsoft_id = "11111111-2222-4333-8444-555555555555";
        set_configured(Provider::Gmail, "google-id", "s3cret");
        set_configured(Provider::Microsoft, microsoft_id, "");
        let gmail = resolve_gmail_embedded_credentials(None);
        // Resolving here keeps Outlook on the user's own registration.
        let microsoft = resolve_credentials(Provider::Microsoft);
        set_configured(Provider::Gmail, "", "");
        set_configured(Provider::Microsoft, "", "");
        assert_eq!(gmail.unwrap(), ("google-id".into(), Some("s3cret".into())));
        assert_eq!(microsoft.unwrap(), (microsoft_id.into(), None));
    }

    #[tokio::test]
    async fn outlook_graph_resolution_order_and_default_constant() {
        assert_eq!(
            OUTLOOK_GRAPH_DEFAULT_CLIENT_ID,
            "d3590ed6-52b3-4102-aeff-aad2292ab01c"
        );
        let source = include_str!("providers.rs");
        assert!(
            source.contains("/// Built-in default OAuth client ID for Microsoft 365 (Outlook Graph)")
                && source.contains("changing this constant alone"),
            "OUTLOOK_GRAPH_DEFAULT_CLIENT_ID must carry its product-position doc comment"
        );

        let _settings = SETTINGS_TEST_LOCK.lock().await;
        let bundle_id = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
        let settings_id = "11111111-2222-4333-8444-555555555555";

        // 1. Account bundle wins over Settings and built-in default.
        set_configured(Provider::Microsoft, settings_id, "");
        let (resolved, secret) =
            resolve_outlook_graph_credentials(Some((bundle_id, Some("ignored")))).unwrap();
        assert_eq!(resolved, bundle_id);
        assert_eq!(secret, None);

        // 2. The Settings field steers the IMAP/SMTP flow only: with a
        //    third-party id configured and no bundle, the Graph path still
        //    resolves the built-in default constant (Drexel's oob round must
        //    not land on an unapproved third-party registration).
        let (resolved, secret) = resolve_outlook_graph_credentials(None).unwrap();
        assert_eq!(resolved, OUTLOOK_GRAPH_DEFAULT_CLIENT_ID);
        assert_eq!(secret, None);

        // 3. An empty setting behaves identically.
        set_configured(Provider::Microsoft, "", "");
        let (resolved, secret) = resolve_outlook_graph_credentials(None).unwrap();
        assert_eq!(resolved, OUTLOOK_GRAPH_DEFAULT_CLIENT_ID);
        assert_eq!(secret, None);

        // Connect path calls the OOB entry with the resolved client ID and Graph /.default scope.
        let mut opened = None;
        let pending = super::super::flow::authorize_with_registration_oob(
            Provider::Microsoft,
            &resolved,
            secret.as_deref(),
            &[MS_GRAPH_DEFAULT_SCOPE],
            None,
            |url| {
                opened = Some(url);
                Ok(())
            },
        )
        .await
        .unwrap();
        let parsed = url::Url::parse(&opened.unwrap()).unwrap();
        let query: HashMap<_, _> = parsed.query_pairs().collect();
        assert_eq!(query["redirect_uri"], super::super::flow::OAUTH_OOB_REDIRECT_URI);
        assert_eq!(query["client_id"], OUTLOOK_GRAPH_DEFAULT_CLIENT_ID);
        assert!(query["scope"].contains(MS_GRAPH_DEFAULT_SCOPE));
        assert_eq!(pending.client_id, OUTLOOK_GRAPH_DEFAULT_CLIENT_ID);
    }
}

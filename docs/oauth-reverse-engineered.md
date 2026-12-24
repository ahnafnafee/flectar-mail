# Reverse-engineered OAuth sign-in (no dev-portal registration)

Goal: sign in to Gmail and Microsoft Graph from an embedded WebView by
borrowing first-party/desktop client registrations, instead of registering
Flectar's own app in Google Cloud / Entra. Verified live 2026-12-24 against
the real authorize and token endpoints (no user credentials: a fake code
distinguishes `invalid_grant` = registration accepted from
`invalid_client` = registration rejected).

## How to tell a registration is accepted

| Provider | Authorize URL | Token POST with fake code |
|---|---|---|
| Google | reaches `accounts.google.com/v3/signin/identifier` (login page) | `invalid_grant` / "Malformed auth code" |
| Microsoft | reaches `login.microsoftonline.com/.../authorize` (login page) | `invalid_grant` / `AADSTS9002313` |

## Gmail — Desktop client, loopback only

Source: Mozilla Thunderbird `OAuth2Providers.sys.mjs` (`accounts.google.com`):
- client_id `406964657835-aq8lmia8j95dhl1a2bvharmfk3t1hgqj.apps.googleusercontent.com`
- client_secret `kSmqreRr0qwBWJgbf5Y-PjSU`, `usePKCE: true`
- auth `https://accounts.google.com/o/oauth2/auth`, token `https://www.googleapis.com/oauth2/v3/token`

Findings:
- `http://127.0.0.1:<any port>/` and `http://localhost:<any port>/` reach
  the sign-in page: Google validates only the loopback shape for Desktop
  clients, so the WebView just intercepts `NavigationStarting`.
- `urn:ietf:wg:oauth:2.0:oob` is **dead**: Google returns "The out-of-band
  (OOB) flow has been blocked" (`invalid_request`). OOB is Microsoft-only.
- Token exchange needs `client_secret` + PKCE `code_verifier`;
  `access_type=offline&prompt=consent` yields the `refresh_token`.
  Refresh is a plain `grant_type=refresh_token` POST with the pair.

Implementation: `crates/flectar-mail-core/src/oauth/embedded.rs`
(`PendingEmbeddedAuth`, `EmbeddedKind::Loopback`), WebView capture in
`src/platform/webview2_oob.rs::capture_embedded_code`, Core entry
`start_gmail_embedded_with_capture` / `finish_gmail_embedded`.

## Microsoft Graph / Outlook — OOB still works

Current default `d3590ed6-52b3-4102-aeff-aad2292ab01c` (Office first-party)
with `urn:ietf:wg:oauth:2.0:oob` + `https://graph.microsoft.com/.default`
reaches the sign-in page. Microsoft has not retired OOB/loopback for
public clients. Thunderbird's own public client
`9e5f94bc-e8a4-4e73-b8be-63364c29d753` (`http://localhost`, no PKCE,
IMAP/SMTP scopes) also reaches sign-in.

Caveats: `/.default` grants every delegated permission of the app for the
Graph resource (use only when admin consent is already granted); refresh
tokens minted under one client ID only refresh under that same ID, which
is why `resolve_outlook_graph_credentials` prefers the stored bundle.

## Trade-offs

Borrowing first-party registrations means the consent screen names
"Microsoft Office" / "Mozilla Thunderbird Email", not Flectar Mail, and
any tenant/Google Workspace policy that blocks those IDs blocks Flectar.
Flectar's own registrations (Settings → Sign-in settings) take precedence
when configured; the borrowed pairs are only fallbacks.

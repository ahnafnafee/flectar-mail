use super::{ActiveHost, DOM_READ_SCRIPT, DomSnapshot, EmbeddedOobHostHandle, OobCaptureResult};
use flectar_mail_core::oauth::oob_capture::{
    is_microsoft_code_page, parse_embedded_redirect_code, parse_oob_dom_payload,
};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;
use tokio::sync::oneshot;

type Inspect = dyn Fn(&str) -> Option<OobCaptureResult> + Send + Sync;
type Launch =
    fn(EmbeddedCaptureLaunch) -> Result<(i64, oneshot::Receiver<OobCaptureResult>), String>;

/// One capture round prepared by the shared sign-in flow.
pub struct EmbeddedCaptureLaunch {
    pub auth_url: String,
    pub expected_redirect: Option<String>,
    pub dom_script: Option<&'static str>,
    pub inspect: Box<Inspect>,
}

struct Bridge {
    launch: Launch,
    cancel: fn(i64),
}

static BRIDGE: OnceLock<Bridge> = OnceLock::new();

pub fn configure_embedded_capture(launch: Launch, cancel: fn(i64)) {
    let _ = BRIDGE.set(Bridge { launch, cancel });
}

pub fn matches_embedded_redirect(url: &str, expected_redirect: Option<&str>) -> bool {
    parse_embedded_redirect_code(url, None, expected_redirect).is_some()
}

pub(super) async fn capture(
    auth_url: String,
    expected_state: String,
    expected_redirect: Option<String>,
    timeout: Duration,
    host_handle: EmbeddedOobHostHandle,
) -> OobCaptureResult {
    let Some(bridge) = BRIDGE.get() else {
        return OobCaptureResult::Unavailable("Android sign-in host is unavailable".into());
    };
    let inspect_redirect = expected_redirect.clone();
    let request = EmbeddedCaptureLaunch {
        auth_url,
        dom_script: expected_redirect.is_none().then_some(DOM_READ_SCRIPT),
        expected_redirect,
        inspect: Box::new(move |raw| {
            if let Some(result) = parse_embedded_redirect_code(
                raw,
                Some(&expected_state),
                inspect_redirect.as_deref(),
            ) {
                return Some(match result {
                    Ok(code) => OobCaptureResult::Captured(code),
                    Err(error) => {
                        let lower = error.to_ascii_lowercase();
                        if ["access_denied", "cancelled", "canceled"]
                            .iter()
                            .any(|marker| lower.contains(marker))
                        {
                            OobCaptureResult::Cancelled
                        } else {
                            OobCaptureResult::Unavailable(error)
                        }
                    }
                });
            }
            if inspect_redirect.is_some() {
                return None;
            }
            // evaluateJavascript encodes the script's JSON string as a JSON value.
            let decoded = serde_json::from_str::<String>(raw).ok()?;
            let snapshot = serde_json::from_str::<DomSnapshot>(&decoded).ok()?;
            if !is_microsoft_code_page(&snapshot.url) {
                return None;
            }
            let code = parse_oob_dom_payload(
                &snapshot.url,
                &snapshot.title,
                &snapshot.fields,
                &snapshot.body,
                Some(&expected_state),
            )?
            .ok()?;
            Some(OobCaptureResult::Captured(code))
        }),
    };
    let (id, receiver) = match (bridge.launch)(request) {
        Ok(pending) => pending,
        Err(error) => return OobCaptureResult::Unavailable(error),
    };
    let host = ActiveHost {
        outcome: Arc::new(Mutex::new(None)),
        close_window: Arc::new(move || (bridge.cancel)(id)),
    };
    host_handle.set_active(host.clone());
    let capture = ActiveCapture {
        handle: host_handle,
        host,
    };
    let result = match tokio::time::timeout(timeout, receiver).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => OobCaptureResult::Cancelled,
        Err(_) => OobCaptureResult::TimedOut,
    };
    capture
        .host
        .outcome
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .unwrap_or(result)
}

struct ActiveCapture {
    handle: EmbeddedOobHostHandle,
    host: ActiveHost,
}

impl Drop for ActiveCapture {
    fn drop(&mut self) {
        let mut active = self
            .handle
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if active
            .as_ref()
            .is_some_and(|host| Arc::ptr_eq(&host.outcome, &self.host.outcome))
        {
            active.take();
        }
        drop(active);
        (self.host.close_window)();
    }
}

use flectar_mail::{
    flectar_mail_core::oauth::oob_capture::OobCaptureResult,
    platform::{EmbeddedCaptureLaunch, configure_embedded_capture, matches_embedded_redirect},
};
use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JClass, JObject, JString, JValue},
    sys::{jboolean, jlong},
};
use std::{
    collections::HashMap,
    sync::{
        Mutex, OnceLock, PoisonError,
        atomic::{AtomicI64, Ordering},
    },
};
use tokio::sync::oneshot;

struct PendingCapture {
    request: EmbeddedCaptureLaunch,
    sender: oneshot::Sender<OobCaptureResult>,
}

pub(super) struct EmbeddedCaptureBridge {
    vm: JavaVM,
    context: GlobalRef,
    pending: Mutex<HashMap<i64, PendingCapture>>,
    next_request: AtomicI64,
}

static BRIDGE: OnceLock<EmbeddedCaptureBridge> = OnceLock::new();

impl EmbeddedCaptureBridge {
    pub(super) fn new(app: &slint::android::AndroidApp) -> jni::errors::Result<Self> {
        // SAFETY: Android retains the VM and Activity for the lifetime of app.
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }?;
        let mut env = vm.attach_current_thread()?;
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
        let context = env
            .call_method(
                &activity,
                "getApplicationContext",
                "()Landroid/content/Context;",
                &[],
            )?
            .l()?;
        let context = env.new_global_ref(context)?;
        drop(env);
        Ok(Self {
            vm,
            context,
            pending: Mutex::new(HashMap::new()),
            next_request: AtomicI64::new(1),
        })
    }

    fn with_activity_class<T>(
        &self,
        operation: impl FnOnce(&mut JNIEnv<'_>, JClass<'_>) -> jni::errors::Result<T>,
    ) -> jni::errors::Result<T> {
        let mut env = self.vm.attach_current_thread()?;
        env.with_local_frame(16, |env| {
            let result = crate::java::app_class(
                env,
                self.context.as_obj(),
                "com.flectar.mail.OAuthWebViewActivity",
            )
            .and_then(|class| operation(env, class));
            if env.exception_check()? {
                env.exception_clear()?;
            }
            result
        })
    }
}

pub(super) fn start(bridge: EmbeddedCaptureBridge) {
    let _ = BRIDGE.set(bridge);
    configure_embedded_capture(launch, cancel);
}

fn launch(
    request: EmbeddedCaptureLaunch,
) -> Result<(i64, oneshot::Receiver<OobCaptureResult>), String> {
    let bridge = BRIDGE
        .get()
        .ok_or("Android sign-in bridge is unavailable")?;
    let request_id = bridge.next_request.fetch_add(1, Ordering::Relaxed);
    let (sender, receiver) = oneshot::channel();
    let result = bridge.with_activity_class(|env, class| {
        let auth_url = env.new_string(&request.auth_url)?;
        let redirect = request
            .expected_redirect
            .as_deref()
            .map(|value| env.new_string(value))
            .transpose()?
            .unwrap_or_default();
        let dom_script = request
            .dom_script
            .map(|value| env.new_string(value))
            .transpose()?
            .unwrap_or_default();
        bridge
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(request_id, PendingCapture { request, sender });
        env.call_static_method(
            class,
            "launch",
            "(Landroid/content/Context;JLjava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
            &[
                JValue::Object(bridge.context.as_obj()),
                JValue::Long(request_id),
                JValue::Object(auth_url.as_ref()),
                JValue::Object(redirect.as_ref()),
                JValue::Object(dom_script.as_ref()),
            ],
        )?;
        Ok(())
    });
    if let Err(error) = result {
        cancel(request_id);
        return Err(format!("could not open Android sign-in: {error}"));
    }
    Ok((request_id, receiver))
}

fn cancel(request_id: i64) {
    let Some(bridge) = BRIDGE.get() else {
        return;
    };
    let pending = bridge
        .pending
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&request_id);
    if pending.is_some() {
        drop(pending);
        let _ = bridge.with_activity_class(|env, class| {
            env.call_static_method(class, "close", "(J)V", &[JValue::Long(request_id)])?;
            Ok(())
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_flectar_mail_OAuthWebViewActivity_nativeEmbeddedRequestActive(
    _env: JNIEnv,
    _class: JClass,
    request_id: jlong,
) -> jboolean {
    BRIDGE
        .get()
        .is_some_and(|bridge| {
            bridge
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains_key(&request_id)
        })
        .into()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_flectar_mail_OAuthWebViewActivity_nativeMatchesRedirect(
    mut env: JNIEnv,
    _class: JClass,
    url: JString,
    expected_redirect: JString,
) -> jboolean {
    let Some(url) = read_string(&mut env, &url) else {
        return 0;
    };
    let redirect = read_string(&mut env, &expected_redirect);
    matches_embedded_redirect(&url, redirect.as_deref()).into()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_flectar_mail_OAuthWebViewActivity_nativeEmbeddedResult(
    mut env: JNIEnv,
    _class: JClass,
    request_id: jlong,
    raw_url_or_dom: JString,
    error: JString,
) -> jboolean {
    let Some(bridge) = BRIDGE.get() else {
        return 0;
    };
    let mut pending = bridge
        .pending
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(capture) = pending.get(&request_id) else {
        return 0;
    };
    let result = if let Some(error) = read_string(&mut env, &error) {
        Some(OobCaptureResult::Unavailable(error))
    } else if let Some(raw) = read_string(&mut env, &raw_url_or_dom) {
        (capture.request.inspect)(&raw)
    } else {
        Some(OobCaptureResult::Cancelled)
    };
    if let Some(result) = result
        && let Some(capture) = pending.remove(&request_id)
    {
        let _ = capture.sender.send(result);
        return 1;
    }
    0
}

fn read_string(env: &mut JNIEnv, value: &JString) -> Option<String> {
    if value.is_null() {
        return None;
    }
    env.get_string(value).ok().map(String::from)
}

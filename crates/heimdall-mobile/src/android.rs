//! What only Android needs: handing rustls-platform-verifier the app's
//! context, so certificates are checked by Android's own trust store and
//! revocation checks, as that crate's Android setup describes. UniFFI
//! cannot pass a JNI environment, so this one call is plain JNI.

use jni::EnvUnowned;
use jni::errors::ThrowRuntimeExAndDefault;
use jni::jni_mangle;
use jni::objects::{JClass, JObject};

/// `HeimdallNative.initTls(context)` in the app: once, at start, before any
/// connection.
#[jni_mangle("fail.terrible.dev.heimdall.engine.HeimdallNative")]
pub fn init_tls<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    context: JObject<'caller>,
) {
    unowned_env
        .with_env(|env| rustls_platform_verifier::android::init_with_env(env, context))
        .resolve::<ThrowRuntimeExAndDefault>();
}

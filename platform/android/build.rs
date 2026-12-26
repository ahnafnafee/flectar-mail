fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Give the app library its packaged name for Android's native loader.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-cdylib-link-arg=-Wl,-soname,libflectar_mail_android.so");
    }
}

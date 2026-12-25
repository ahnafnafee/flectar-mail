# Local Windows driver for the Android release build.
# Reuses scripts/build-android-libraries.sh (two Rust cdylib builds +
# entry.c) and the Gradle wrapper, signing with the local test keystore
# at ~/.local/share/flectar-mail/android/test-signing.keystore
# (alias androiddebugkey, store/key password "android").
# Produces target/android/release/flectar-mail.apk and .aab.
# The production CI build (scripts/build-android-release.sh) uses the
# pinned app/upload keystores and OAuth verification instead.
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$bash = "C:\Program Files\Git\bin\bash.exe"
$jdk = "C:\Program Files\Eclipse Adoptium\jdk-21.0.2.13-hotspot"
$sdk = "$env:LOCALAPPDATA\Android\Sdk"
$ndk = "$sdk\ndk\30.0.14904198"

$env:JAVA_HOME = $jdk
$env:ANDROID_HOME = $sdk
$env:ANDROID_SDK_ROOT = $sdk
$env:ANDROID_NDK_HOME = $ndk
$env:ANDROID_NDK_ROOT = $ndk
$env:CARGO_TARGET_DIR = "$root\target"
$env:FLECTAR_ANDROID_VERSION_NAME = "0.1.0-beta.3"
$env:FLECTAR_ANDROID_VERSION_CODE = "3"
$env:FLECTAR_ANDROID_KEYSTORE = "$env:USERPROFILE\.local\share\flectar-mail\android\test-signing.keystore"
$env:FLECTAR_ANDROID_KEYSTORE_PASSWORD = "android"
$env:FLECTAR_ANDROID_KEY_ALIAS = "androiddebugkey"
$env:FLECTAR_ANDROID_KEY_PASSWORD = "android"

$toolchain = "$ndk\toolchains\llvm\prebuilt\windows-x86_64\bin"
$staging = "$root\target\android\local-release\arm64-v8a"
$jniDir = "$staging\gradle-jni\arm64-v8a"
New-Item -ItemType Directory -Force -Path $jniDir | Out-Null

# MSYS form for native .exe argv (bash converts /c/... for .exes).
$toolchainUnix = $toolchain -replace '\\', '/' -replace '^([A-Za-z]):', '/$1'
$jniDirUnix = $jniDir -replace '\\', '/' -replace '^([A-Za-z]):', '/$1'
$env:TOOLCHAIN = $toolchainUnix
$env:JNI_DIR = $jniDirUnix

Write-Host "== Build NDK clang wrapper (real exe; NDK scripts fail as linkers) =="
$wrapperDir = "$root\target\android\toolchain"
New-Item -ItemType Directory -Force -Path $wrapperDir | Out-Null
$wrapperExe = "$wrapperDir\cc-aarch64-linux-android26.exe"
if (-not (Test-Path $wrapperExe)) {
    cmd /c "call `"C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat`" >NUL && cl /O2 /Fe:`"$wrapperExe`" scripts\android-clang-wrapper.c"
    if ($LASTEXITCODE -ne 0) { throw "clang wrapper build failed" }
}
# (No clang.exe beside the wrapper: cc-rs would use it instead of the
# wrapper, and without its NDK sysroot it finds no stddef.h.)
# cc-rs uses the NDK bash-script compilers; Rust's linker is the real
# clang.exe via platform/android/.cargo/config.toml (linker-flavor clang).
$env:CC_aarch64_linux_android = "$toolchain\aarch64-linux-android26-clang"
$env:CXX_aarch64_linux_android = "$toolchain\aarch64-linux-android26-clang++"
$env:AR_aarch64_linux_android = "$toolchain\llvm-ar.exe"
Remove-Item Env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER -ErrorAction SilentlyContinue

Write-Host "== Rust release libraries (arm64-v8a) =="
& $bash -c 'export PATH=/c/Users/ahnaf/.rustup/toolchains/1.99.1-x86_64-pc-windows-msvc/bin:$PATH; bash scripts/build-android-libraries.sh "$TOOLCHAIN" "$JNI_DIR"'
if ($LASTEXITCODE -ne 0) { throw "build-android-libraries.sh failed" }

Write-Host "== Stage PDFium (cached) =="
python scripts/stage-pdfium.py android-arm64 $jniDir --cache "$root\target\pdfium-downloads"
if ($LASTEXITCODE -ne 0) { throw "stage-pdfium.py failed" }

Write-Host "== Gradle assembleRelease + bundleRelease =="
& "$root\platform\android\gradle\gradlew.bat" --no-daemon --project-cache-dir "$staging\gradle-cache" -p "$root\platform\android\gradle" -PflectarLocalArm64Release=true :app:assembleRelease :app:bundleRelease
if ($LASTEXITCODE -ne 0) { throw "gradle release build failed" }

$out = "$root\target\android\release"
New-Item -ItemType Directory -Force -Path $out | Out-Null
Copy-Item "$staging\gradle\app\outputs\apk\release\app-release.apk" "$out\flectar-mail.apk" -Force
Copy-Item "$staging\gradle\app\outputs\bundle\release\app-release.aab" "$out\flectar-mail.aab" -Force

Write-Host "== Verify APK signature (APK Signature Scheme v2; jarsigner only sees v1) =="
$apksigner = Get-ChildItem "$sdk\build-tools" -Recurse -Filter apksigner.bat -ErrorAction Stop |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1 -ExpandProperty FullName
& $apksigner verify --verbose "$out\flectar-mail.apk"
if ($LASTEXITCODE -ne 0) { throw "apksigner verify failed" }
Write-Host "Release artifacts:"
Get-ChildItem $out | Select Name, Length, LastWriteTime

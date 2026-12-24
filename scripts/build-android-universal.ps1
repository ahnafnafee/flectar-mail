# Local Windows driver for a universal Android release APK/AAB.
# Builds the Rust cdylib pair + entry.c for every requested ABI into
# target/android/gradle-jni/<abi>/, stages PDFium for each ABI, then runs
# Gradle :app:assembleRelease :app:bundleRelease. Gradle packages every
# jniLibs folder found under target/android/gradle-jni, so the resulting
# APK contains all ABIs (arm64-v8a + x86_64 by default; armeabi-v7a and x86
# are opt-in because skia-bindings has no prebuilt 32-bit binaries and
# compiles Skia from source).
# Signing uses the local test keystore (alias androiddebugkey, password
# "android"), same as build-android-release-local.ps1.
param(
    [string[]]$Abis = @("arm64-v8a", "x86_64")
)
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
$env:ANDROID_NDK = $ndk
$env:CARGO_TARGET_DIR = "$root\target"
$env:FLECTAR_ANDROID_VERSION_NAME = "0.1.0-beta.3"
$env:FLECTAR_ANDROID_VERSION_CODE = "3"
$env:FLECTAR_ANDROID_KEYSTORE = "$env:USERPROFILE\.local\share\flectar-mail\android\test-signing.keystore"
$env:FLECTAR_ANDROID_KEYSTORE_PASSWORD = "android"
$env:FLECTAR_ANDROID_KEY_ALIAS = "androiddebugkey"
$env:FLECTAR_ANDROID_KEY_PASSWORD = "android"

$toolchain = "$ndk\toolchains\llvm\prebuilt\windows-x86_64\bin"
$toolchainUnix = $toolchain -replace '\\', '/' -replace '^([A-Za-z]):', '/$1'
$env:TOOLCHAIN = $toolchainUnix

$abiMap = @{
    "arm64-v8a"   = @{ Rust = "aarch64-linux-android";  Pdfium = "android-arm64" }
    "x86_64"      = @{ Rust = "x86_64-linux-android";   Pdfium = "android-x64" }
    "armeabi-v7a" = @{ Rust = "armv7-linux-androideabi"; Pdfium = "android-arm" }
    "x86"         = @{ Rust = "i686-linux-android";     Pdfium = "android-x86" }
}

foreach ($abi in $Abis) {
    if (-not $abiMap.ContainsKey($abi)) { throw "Unknown ABI: $abi" }
    $rustTarget = $abiMap[$abi].Rust
    $pdfiumTarget = $abiMap[$abi].Pdfium
    $jniDir = "$root\target\android\gradle-jni\$abi"
    New-Item -ItemType Directory -Force -Path $jniDir | Out-Null
    $env:JNI_DIR = ($jniDir -replace '\\', '/' -replace '^([A-Za-z]):', '/$1')

    # cc-rs variables are per Rust target triple (underscores).
    $ccVar = "CC_" + ($rustTarget -replace '-', '_')
    $cxxVar = "CXX_" + ($rustTarget -replace '-', '_')
    $arVar = "AR_" + ($rustTarget -replace '-', '_')
    Set-Item "env:$ccVar" "$toolchain\${rustTarget}26-clang"
    Set-Item "env:$cxxVar" "$toolchain\${rustTarget}26-clang++"
    Set-Item "env:$arVar" "$toolchain\llvm-ar.exe"
    Remove-Item "Env:CARGO_TARGET_$($rustTarget.ToUpper() -replace '-', '_')_LINKER" -ErrorAction SilentlyContinue

    Write-Host "== Rust release libraries ($abi / $rustTarget) =="
    $bashCmd = "export PATH=/c/Users/ahnaf/.rustup/toolchains/1.99.1-x86_64-pc-windows-msvc/bin:`$PATH; bash scripts/build-android-libraries.sh `"`$TOOLCHAIN`" `"`$JNI_DIR`" --target $rustTarget"
    & $bash -c $bashCmd
    if ($LASTEXITCODE -ne 0) { throw "build-android-libraries.sh failed for $abi" }

    Write-Host "== Stage PDFium ($pdfiumTarget -> $abi) =="
    python scripts/stage-pdfium.py $pdfiumTarget $jniDir --cache "$root\target\pdfium-downloads"
    if ($LASTEXITCODE -ne 0) { throw "stage-pdfium.py failed for $abi" }
}

Write-Host "== Gradle assembleRelease + bundleRelease (universal) =="
& "$root\platform\android\gradle\gradlew.bat" --no-daemon --project-cache-dir "$root\target\android\gradle-cache" -p "$root\platform\android\gradle" :app:assembleRelease :app:bundleRelease
if ($LASTEXITCODE -ne 0) { throw "gradle release build failed" }

$out = "$root\target\android\release"
New-Item -ItemType Directory -Force -Path $out | Out-Null
Copy-Item "$root\target\android\gradle\app\outputs\apk\release\app-release.apk" "$out\flectar-mail-universal.apk" -Force
Copy-Item "$root\target\android\gradle\app\outputs\bundle\release\app-release.aab" "$out\flectar-mail-universal.aab" -Force

Write-Host "== Verify APK signature (APK Signature Scheme v2) =="
$apksigner = Get-ChildItem "$sdk\build-tools" -Recurse -Filter apksigner.bat -ErrorAction Stop |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1 -ExpandProperty FullName
& $apksigner verify --verbose "$out\flectar-mail-universal.apk"
if ($LASTEXITCODE -ne 0) { throw "apksigner verify failed" }
Write-Host "Universal release artifacts:"
Get-ChildItem "$out\flectar-mail-universal.*" | Select Name, Length, LastWriteTime

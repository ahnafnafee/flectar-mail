# Quick local debug APK. Run with pwsh -File scripts/build-android-dev.ps1
# for an arm64 phone or add -Abi x86_64 for an Intel/AMD emulator.
# Use build-android-universal.ps1 for the Material look and release bundles.
[CmdletBinding(SupportsShouldProcess)]
param(
    [ValidateSet("arm64-v8a", "x86_64")]
    [string]$Abi = "arm64-v8a"
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$Abi = $Abi.ToLowerInvariant()
if ($Abi -eq "arm64-v8a") {
    $target = "aarch64-linux-android"
    $pdfium = "android-arm64"
} else {
    $target = "x86_64-linux-android"
    $pdfium = "android-x64"
}

# Use the same NDK and target flags as .cargo/config.toml. Keep JNI files
# separate from release staging and from the other architecture.
$sdk = "$env:LOCALAPPDATA\Android\Sdk"
$ndk = "$sdk\ndk\30.0.14904198"
$toolchain = "$ndk\toolchains\llvm\prebuilt\windows-x86_64\bin"
$bash = "$env:ProgramFiles\Git\bin\bash.exe"
$gradle = "$root\platform\android\gradle"
$out = "$root\target\android\dev\$Abi"
$jni = "$out\gradle-jni\$Abi"
$apk = "$out\gradle\app\outputs\apk\debug\app-debug.apk"
if (-not $PSCmdlet.ShouldProcess($apk, "Build $target --debug --single-look with $pdfium and :app:assembleDebug")) {
    return
}

$env:ANDROID_HOME = $env:ANDROID_SDK_ROOT = $sdk
$env:ANDROID_NDK = $env:ANDROID_NDK_HOME = $env:ANDROID_NDK_ROOT = $ndk
$suffix = $target.Replace("-", "_")
Set-Item "Env:CC_$suffix" "$toolchain\${target}26-clang"
Set-Item "Env:CXX_$suffix" "$toolchain\${target}26-clang++"
Set-Item "Env:AR_$suffix" "$toolchain\llvm-ar.exe"
Set-Item "Env:CARGO_TARGET_$($suffix.ToUpperInvariant())_LINKER" "$toolchain\clang.exe"

# Keep the PDFium files untouched on warm builds. Check the script containing
# the archive pins and every staged file, including the license notices.
function Get-PdfiumFingerprint {
    $library = "$jni\libpdfium.so"
    $licenses = "$jni\pdfium-licenses"
    if (!(Test-Path -LiteralPath $library -PathType Leaf) -or
        !(Test-Path -LiteralPath "$licenses\build.json" -PathType Leaf)) { return }
    $files = @(Get-Item -LiteralPath "$root\scripts\stage-pdfium.py", $library)
    $files += @(Get-ChildItem -LiteralPath $licenses -File -Recurse | Sort-Object FullName)
    $lines = foreach ($file in $files) {
        "$((Get-FileHash -LiteralPath $file.FullName).Hash) $($file.FullName)"
    }
    return (@($pdfium) + $lines) -join "`n"
}

Push-Location $root
try {
    & rustup run 1.99.1-x86_64-pc-windows-msvc $bash scripts/build-android-libraries.sh `
        $toolchain.Replace("\", "/") $jni.Replace("\", "/") --target $target --debug --single-look
    if ($LASTEXITCODE -ne 0) { throw "Native debug build failed for $Abi" }
    $stamp = "$out\pdfium.sha256"
    $state = Get-PdfiumFingerprint
    if (!$state -or !(Test-Path -LiteralPath $stamp -PathType Leaf) -or
        $state -cne (Get-Content -LiteralPath $stamp -Raw)) {
        & python scripts/stage-pdfium.py $pdfium $jni --cache "$root\target\pdfium-downloads"
        if ($LASTEXITCODE -ne 0) { throw "PDFium staging failed for $Abi" }
        $state = Get-PdfiumFingerprint
        if (!$state) { throw "Missing staged PDFium files for $Abi" }
        Set-Content -LiteralPath $stamp -Value $state -NoNewline
    }
    & "$gradle\gradlew.bat" --project-cache-dir "$out\gradle-cache" -p $gradle `
        "-PflectarDevAbi=$Abi" :app:assembleDebug
    if ($LASTEXITCODE -ne 0) { throw "Gradle debug build failed for $Abi" }
    Get-Item -LiteralPath $apk | Select-Object FullName, Length, LastWriteTime
} finally {
    Pop-Location
}

# Stage target/package/windows the way installer.iss expects it, then compile
# the setup with Inno Setup 6. Use -BuildRelease to build both looks
# with the same Cargo flags, or run after `cargo build --release`.
#
# Build note: with the profile's C archives (aws-lc-sys), lib.exe intermittently
# dies with LNK1104 on a response temp file inside %TEMP% while the user Temp
# directory carries years of clutter. If that recurs, run the build with TEMP
# and TMP pointed at a clean directory:
#   $env:TEMP = $env:TMP = "C:\Users\ahnaf\Postman\tmp-fa\ltmp"
#
#   pwsh -NoProfile -File platform/windows/package.ps1 [-Arch x64] [-SkipIscc] [-BuildRelease] [-BuildLook] [-Install]
#
# The staged layout mirrors the installed directory: the exe, pdfium.dll,
# dxcompiler.dll (GPU renderer), flectar-mail-look.dll (Windows-style look),
# the root notices, LICENSES (repo texts plus the two bundled font families)
# and PDFium/DirectX licenses from the same pinned archives as CI.
#
# -BuildLook rebuilds the app as a cdylib (cargo rustc --lib --crate-type
# cdylib, look-windows) the way .github/workflows/native-platforms.yml does,
# then stages it as flectar-mail-look.dll beside the exe. It takes as long as
# the exe build. Without -BuildLook, an existing target/release/flectar_mail.dll
# is staged if present; otherwise the look is optional at runtime.
# -Install runs the finished setup silently into
# %LOCALAPPDATA%\Programs\Flectar Mail and verifies the payload landed.
param(
    [ValidateSet("x64", "arm64")]
    [string]$Arch = "x64",
    [switch]$SkipIscc,
    [switch]$BuildRelease,
    [switch]$BuildLook,
    [switch]$SkipLook,
    [switch]$Install
)
$ErrorActionPreference = "Stop"
$repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$target = Join-Path $repo "target"
$packageRoot = Join-Path $target "package"
$pkg = Join-Path $packageRoot "windows"
$exe = Join-Path $target "release\flectar-mail.exe"
$lookDll = Join-Path $target "release\flectar_mail.dll"

foreach ($directory in @($target, $packageRoot, $pkg)) {
    if (Test-Path -LiteralPath $directory) {
        $item = Get-Item -LiteralPath $directory
        if ($item.FullName -ine $directory -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Unexpected Windows staging path: $directory"
        }
    }
}
# A different CRT flag for the executable and the DLL would compile their
# shared dependencies twice. Match native-platforms.yml for both invocations.
function Invoke-WindowsCargoBuild([string]$LogName, [string[]]$CargoArgs) {
    $log = Join-Path $target $LogName
    $savedRustflags = $env:RUSTFLAGS
    $PSNativeCommandUseErrorActionPreference = $false
    Push-Location $repo
    try {
        $env:RUSTFLAGS = "-C target-feature=+crt-static -C link-arg=/STACK:8000000"
        if (Get-Command rustup -ErrorAction SilentlyContinue) {
            & rustup run 1.99.1-x86_64-pc-windows-msvc cargo @CargoArgs 2>&1 |
                ForEach-Object { $_.ToString() } | Tee-Object -FilePath $log
        } else {
            & cargo @CargoArgs 2>&1 |
                ForEach-Object { $_.ToString() } | Tee-Object -FilePath $log
        }
        if ($LASTEXITCODE -ne 0) { throw "Cargo failed with exit $LASTEXITCODE. See $log" }
    } finally {
        $env:RUSTFLAGS = $savedRustflags
        Pop-Location
    }
}

if ($BuildLook -and $SkipLook) { throw "Choose either -BuildLook or -SkipLook." }
if ($BuildRelease) {
    New-Item -ItemType Directory -Path $target -Force | Out-Null
    Invoke-WindowsCargoBuild "windows-app-build.log" @("build", "--release", "--locked")
    $BuildLook = -not $SkipLook
}
if (-not (Test-Path -LiteralPath $exe)) {
    throw "target\release\flectar-mail.exe is missing. Use -BuildRelease to build it."
}
if ($BuildLook) {
    Invoke-WindowsCargoBuild "windows-look-build.log" @(
        "rustc", "--locked", "--verbose", "--color", "never", "--release", "--lib", "--crate-type", "cdylib",
        "--no-default-features", "--features", "remote-content,gpu-renderer,look-windows"
    )
    if (-not (Test-Path -LiteralPath $lookDll)) { throw "look build produced no $lookDll" }
}
if (Test-Path -LiteralPath $pkg) {
    Remove-Item -LiteralPath $pkg -Recurse -Force
}
New-Item -ItemType Directory -Path $pkg -Force | Out-Null
Copy-Item -LiteralPath $exe -Destination $pkg
if ((Test-Path -LiteralPath $lookDll) -and -not $SkipLook) {
    Copy-Item -LiteralPath $lookDll -Destination (Join-Path $pkg "flectar-mail-look.dll")
    Write-Host "Staged flectar-mail-look.dll (Windows-style look)."
} elseif ($BuildLook) {
    throw "flectar_mail.dll missing after look build."
} else {
    Write-Host "No flectar-mail-look.dll staged (pass -BuildLook to build it)."
}

& python (Join-Path $repo "scripts\stage-pdfium.py") "win-$Arch" $pkg --cache (Join-Path $target "pdfium-cache")
if ($LASTEXITCODE -ne 0) { throw "PDFium staging failed." }

# GPU renderer: wgpu uses dxcompiler.dll beside the exe, falling back to the
# much slower d3dcompiler_47.dll otherwise (scripts/stage-dxc.py).
& python (Join-Path $repo "scripts\stage-dxc.py") $Arch $pkg
if ($LASTEXITCODE -ne 0) { throw "DirectX Shader Compiler staging failed." }

foreach ($doc in @("LICENSE", "README.md", "THIRD_PARTY_NOTICES.md")) {
    Copy-Item (Join-Path $repo $doc) $pkg
}

$lic = Join-Path $pkg "LICENSES"
Copy-Item (Join-Path $repo "LICENSES") $lic -Recurse
foreach ($family in @(
    @{ Dir = "google-sans-flex"; Name = "Google Sans Flex" },
    @{ Dir = "noto-emoji"; Name = "Noto Emoji" }
)) {
    Copy-Item (Join-Path $repo "resources\fonts\$($family.Dir)") (Join-Path $lic $family.Name) -Recurse
}

$manifest = Get-Content -LiteralPath (Join-Path $repo "Cargo.toml") -Raw
$version = [regex]::Match($manifest, '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
if (-not $version) { throw "The app version is missing from Cargo.toml." }
$nativeVersion = ($version -replace '[-+].*$', "") + ".0"

# The look DLL is the app built again, so the compressor finds the shared
# bytes only while the exe's start is still in its dictionary (installer.iss).
# CI enforces the same bound; check it here before ISCC wastes the compile.
$iss = Join-Path $repo "platform\windows\installer.iss"
$dictionaryKb = [int64](Select-String -Path $iss -Pattern '^LZMADictionarySize=(\d+)$').Matches[0].Groups[1].Value
$dictionary = $dictionaryKb * 1KB
$payload = @(Get-ChildItem -LiteralPath $pkg -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -in @("flectar-mail.exe", "flectar-mail-look.dll") })
if ($payload.Count) {
    $largest = ($payload | Measure-Object Length -Maximum).Maximum
    if ($largest + 16MB -gt $dictionary) {
        throw "The app is $largest bytes, too large for the installer's $dictionary byte dictionary. Raise LZMADictionarySize in platform/windows/installer.iss."
    }
}

$fileCount = (Get-ChildItem -LiteralPath $pkg -Recurse -File | Measure-Object).Count
Write-Host "Staged $fileCount files; version $version (native $nativeVersion)."
if ($SkipIscc) { return }

$iscc = (Get-Command iscc -ErrorAction SilentlyContinue).Source
if (-not $iscc) {
    $iscc = Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe"
}
if (-not $iscc -or -not (Test-Path $iscc)) {
    throw "ISCC.exe not found; install Inno Setup 6 (winget install JRSoftware.InnoSetup)."
}

& $iscc "/DAppVersion=$version" "/DNativeVersion=$nativeVersion" "/DArch=$Arch" `
    (Join-Path $repo "platform\windows\installer.iss")
if ($LASTEXITCODE -ne 0) { throw "ISCC failed with exit $LASTEXITCODE" }
$setup = Join-Path $repo "target\flectar-mail-windows-$Arch-setup.exe"
Get-Item $setup | Select-Object FullName, Length, LastWriteTime | Format-List

if ($Install) {
    $dest = Join-Path $env:LOCALAPPDATA "Programs\Flectar Mail"
    $installLog = Join-Path $target "windows-setup-install.log"
    $setupArgs = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', ('/LOG="{0}"' -f $installLog)
    $proc = Start-Process $setup -ArgumentList $setupArgs -Wait -PassThru
    if ($proc.ExitCode -ne 0) { throw "Installed setup failed with exit $($proc.ExitCode). See $installLog" }
    foreach ($name in @("flectar-mail.exe", "flectar-mail-look.dll", "dxcompiler.dll", "pdfium.dll")) {
        if (-not (Test-Path -LiteralPath (Join-Path $dest $name))) { throw "Installed $name is missing in $dest" }
    }
    Write-Host "Installed $version to $dest"
}

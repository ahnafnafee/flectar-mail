# Stage target/package/windows the way installer.iss expects it, then compile
# the setup with Inno Setup 6. Run after `cargo build --release`.
#
# Build note: with the profile's C archives (aws-lc-sys), lib.exe intermittently
# dies with LNK1104 on a response temp file inside %TEMP% while the user Temp
# directory carries years of clutter. If that recurs, run the build with TEMP
# and TMP pointed at a clean directory:
#   $env:TEMP = $env:TMP = "C:\Users\ahnaf\Postman\tmp-fa\ltmp"
#
#   pwsh -NoProfile -File platform/windows/package.ps1 [-Arch x64] [-SkipIscc]
#
# The staged layout mirrors the installed directory: the exe, pdfium.dll, the
# root notices, LICENSES (repo texts plus the two bundled font families) and
# the pdfium license folder that pdfium-render's build script downloads.
param(
    [ValidateSet("x64", "arm64")]
    [string]$Arch = "x64",
    [switch]$SkipIscc
)
$ErrorActionPreference = "Stop"
$repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$pkg = Join-Path $repo "target\package\windows"

Remove-Item $pkg -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Path $pkg -Force | Out-Null

$exe = Join-Path $repo "target\release\flectar-mail.exe"
if (-not (Test-Path $exe)) {
    throw "target\release\flectar-mail.exe is missing; run cargo build --release first."
}
Copy-Item $exe $pkg

$pdfium = Get-ChildItem (Join-Path $repo "target\release") -Recurse -Filter "pdfium.dll" -ErrorAction SilentlyContinue |
    Select-Object -First 1
if ($pdfium) {
    Copy-Item $pdfium.FullName $pkg
} else {
    Write-Warning "pdfium.dll not found under target\release; the installer will omit it."
}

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

$pdfLic = Get-ChildItem (Join-Path $repo "target\release\build") -Recurse -Directory -Filter "pdfium-licenses" -ErrorAction SilentlyContinue |
    Select-Object -First 1
if ($pdfLic) {
    Copy-Item $pdfLic.FullName (Join-Path $pkg "pdfium-licenses") -Recurse
} else {
    Write-Warning "pdfium-licenses not found under target\release\build; the installer will omit it."
}

$core = Get-Content (Join-Path $repo "crates\flectar-mail-core\Cargo.toml") -Raw
$version = [regex]::Match($core, 'version = "([^"]+)"').Groups[1].Value
$nativeVersion = ($version -replace '[-+].*$', "") + ".0"

$iscc = (Get-Command iscc -ErrorAction SilentlyContinue).Source
if (-not $iscc) {
    $iscc = Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe"
}
if (-not $iscc -or -not (Test-Path $iscc)) {
    throw "ISCC.exe not found; install Inno Setup 6 (winget install JRSoftware.InnoSetup)."
}

Write-Host "Staged $(Get-ChildItem $pkg -Recurse -File | Measure-Object).Count files; version $version (native $nativeVersion)."
if ($SkipIscc) { return }

& $iscc "/DAppVersion=$version" "/DNativeVersion=$nativeVersion" "/DArch=$Arch" `
    (Join-Path $repo "platform\windows\installer.iss")
if ($LASTEXITCODE -ne 0) { throw "ISCC failed with exit $LASTEXITCODE" }
$setup = Join-Path $repo "target\flectar-mail-windows-$Arch-setup.exe"
Get-Item $setup | Select-Object FullName, Length, LastWriteTime | Format-List
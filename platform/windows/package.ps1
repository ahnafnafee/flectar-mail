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
# PDFium licenses from the same pinned archive as CI.
param(
    [ValidateSet("x64", "arm64")]
    [string]$Arch = "x64",
    [switch]$SkipIscc
)
$ErrorActionPreference = "Stop"
$repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$target = Join-Path $repo "target"
$packageRoot = Join-Path $target "package"
$pkg = Join-Path $packageRoot "windows"
$exe = Join-Path $target "release\flectar-mail.exe"
if (-not (Test-Path -LiteralPath $exe)) {
    throw "target\release\flectar-mail.exe is missing; run cargo build --release first."
}

foreach ($directory in @($target, $packageRoot, $pkg)) {
    if (Test-Path -LiteralPath $directory) {
        $item = Get-Item -LiteralPath $directory
        if ($item.FullName -ine $directory -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Unexpected Windows staging path: $directory"
        }
    }
}
if (Test-Path -LiteralPath $pkg) {
    Remove-Item -LiteralPath $pkg -Recurse -Force
}
New-Item -ItemType Directory -Path $pkg -Force | Out-Null
Copy-Item -LiteralPath $exe -Destination $pkg

& python (Join-Path $repo "scripts\stage-pdfium.py") "win-$Arch" $pkg --cache (Join-Path $target "pdfium-cache")
if ($LASTEXITCODE -ne 0) { throw "PDFium staging failed." }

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
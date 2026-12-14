param(
    [switch]$SkipAppBuild,
    [string]$DistDir = "dist\yourust-win-x64",
    [string]$OutExe = "dist\YouRust-Setup-x64.exe"
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
Push-Location $Root

try {
    $DistAbs = if ([System.IO.Path]::IsPathRooted($DistDir)) { $DistDir } else { Join-Path $Root $DistDir }
    $OutAbs = if ([System.IO.Path]::IsPathRooted($OutExe)) { $OutExe } else { Join-Path $Root $OutExe }

    if ((-not $SkipAppBuild) -or (-not (Test-Path (Join-Path $DistAbs "yourust-egui.exe")))) {
        $tc = Join-Path $env:USERPROFILE ".rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin"
        if ((Test-Path $tc) -and (Test-Path (Join-Path $Root "target\tools\ld.exe"))) {
            $env:PATH = "$Root\bin;$Root\target\tools;$tc;$env:PATH"
            $env:RUSTFLAGS = "-C linker=$Root\target\tools\ld.exe -C dlltool=$Root\target\tools\llvm-dlltool.exe -C link-self-contained=yes"
        }
        & (Join-Path $PSScriptRoot "package-release.ps1") -OutDir $DistDir
        if ($LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }
    }

    $CargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
    $CargoExe = if ($CargoCmd) { $CargoCmd.Source } else { Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe" }
    if (-not (Test-Path $CargoExe)) {
        Write-Error "cargo.exe not found in PATH or at $CargoExe."
    }

    & $CargoExe build --release -p yourust-setup --offline
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }

    $StubExe = Join-Path $Root "target\release\yourust-setup.exe"
    $AppExe = Join-Path $DistAbs "yourust-egui.exe"
    $MpvDll = Join-Path $DistAbs "libmpv-2.dll"
    $WebViewDll = Join-Path $DistAbs "WebView2Loader.dll"
    $YtDlpExe = Join-Path $DistAbs "yt-dlp.exe"
    $ConfigFile = Join-Path $DistAbs "config.example.toml"
    $IconFile = Join-Path $Root "crates\yourust-egui\assets\icon\icon.ico"

    foreach ($req in @($StubExe, $AppExe, $MpvDll, $WebViewDll, $YtDlpExe, $ConfigFile, $IconFile)) {
        if (-not (Test-Path $req)) {
            Write-Error "Missing required installer input: $req"
        }
    }

    $WorkDir = Join-Path $Root "target\tmp\setup-stage"
    if (Test-Path $WorkDir) {
        Remove-Item -Recurse -Force $WorkDir
    }
    $StageDir = Join-Path $WorkDir "payload"
    New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

    Copy-Item $AppExe (Join-Path $StageDir "yourust-egui.exe")
    Copy-Item $MpvDll (Join-Path $StageDir "libmpv-2.dll")
    Copy-Item $WebViewDll (Join-Path $StageDir "WebView2Loader.dll")
    Copy-Item $YtDlpExe (Join-Path $StageDir "yt-dlp.exe")
    Copy-Item $ConfigFile (Join-Path $StageDir "config.example.toml")
    Copy-Item $IconFile (Join-Path $StageDir "yourust.ico")

    $ReadmeTxt = @"
YouRust - Ung dung nghe nhac YouTube Music native, nhe cho Windows.
Du an ca nhan, khong lien ket voi YouTube/Google (Not affiliated with YouTube or Google).

THU MUC CAI DAT:
- Chay yourust-egui.exe hoac shortcut YouRust tren Desktop / Start Menu.
- Thu muc nay da co san libmpv-2.dll, WebView2Loader.dll va yt-dlp.exe.
- De go cai dat: dung Windows Settings -> Installed Apps -> YouRust
  hoac chay Uninstall-YouRust.exe --uninstall trong thu muc nay.
- Du lieu nguoi dung (%LOCALAPPDATA%\yourust va %APPDATA%\yourust) duoc giu lai khi go cai dat.
"@
    Set-Content -Path (Join-Path $StageDir "README.txt") -Value $ReadmeTxt -Encoding UTF8

    $hashLines = Get-ChildItem $StageDir -File | Sort-Object Name | ForEach-Object {
        $h = (Get-FileHash -Path $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        "$h  $($_.Name)"
    }
    Set-Content -Path (Join-Path $StageDir "SHA256SUMS.txt") -Value $hashLines -Encoding UTF8

    $PayloadZip = Join-Path $WorkDir "payload.zip"
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::CreateFromDirectory(
        $StageDir,
        $PayloadZip,
        [System.IO.Compression.CompressionLevel]::Optimal,
        $false
    )

    $OutParent = Split-Path -Parent $OutAbs
    if ($OutParent) {
        New-Item -ItemType Directory -Force -Path $OutParent | Out-Null
    }
    if (Test-Path $OutAbs) {
        Remove-Item -Force $OutAbs
    }

    $stubBytes = [System.IO.File]::ReadAllBytes($StubExe)
    $zipBytes = [System.IO.File]::ReadAllBytes($PayloadZip)
    $shaBytes = [System.Security.Cryptography.SHA256]::Create().ComputeHash($zipBytes)
    $magicBytes = [System.Text.Encoding]::ASCII.GetBytes("YRSTINST")
    $offsetBytes = [System.BitConverter]::GetBytes([uint64]$stubBytes.Length)
    $lenBytes = [System.BitConverter]::GetBytes([uint64]$zipBytes.Length)

    $fs = [System.IO.File]::Create($OutAbs)
    try {
        $fs.Write($stubBytes, 0, $stubBytes.Length)
        $fs.Write($zipBytes, 0, $zipBytes.Length)
        $fs.Write($magicBytes, 0, $magicBytes.Length)
        $fs.Write($offsetBytes, 0, $offsetBytes.Length)
        $fs.Write($lenBytes, 0, $lenBytes.Length)
        $fs.Write($shaBytes, 0, $shaBytes.Length)
    }
    finally {
        $fs.Dispose()
    }

    $InstallerItem = Get-Item $OutAbs
    $InstallerHash = (Get-FileHash -Path $OutAbs -Algorithm SHA256).Hash.ToLowerInvariant()
    $SumOut = [System.IO.Path]::ChangeExtension($OutAbs, ".sha256.txt")
    Set-Content -Path $SumOut -Value "$InstallerHash  $($InstallerItem.Name)" -Encoding UTF8

    Remove-Item -Recurse -Force $WorkDir

    Write-Host ("Created installer: {0} ({1:N0} bytes)" -f $InstallerItem.FullName, $InstallerItem.Length)
    Write-Host ("Stub size:         {0:N0} bytes" -f $stubBytes.Length)
    Write-Host ("Payload ZIP size:  {0:N0} bytes" -f $zipBytes.Length)
    Write-Host ("Installer SHA-256: {0}" -f $InstallerHash)
}
finally {
    Pop-Location
}

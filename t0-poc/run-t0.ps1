param(
    [string]$Url = "https://music.youtube.com/watch?v=HOxWN893k9k",
    [int]$PlaySecs = 25
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$BinDir = Join-Path $RepoRoot "bin"
$ExePath = Join-Path $RepoRoot "t0-poc\target\release\yourust-t0-poc.exe"
$LogPath = Join-Path $PSScriptRoot "last-run.log"

if (-not (Test-Path $ExePath)) {
    Write-Error "Binary not found: $ExePath. Run cargo build --release in t0-poc first."
}

$env:PATH = "$BinDir;$env:PATH"
Write-Host "Running YouRust T0 feasibility test..."
Write-Host "Log will also be saved to: $LogPath (no cookies/secrets are logged)"

& $ExePath $Url --bin-dir $BinDir --play-secs $PlaySecs 2>&1 | Tee-Object -FilePath $LogPath
$exitCode = $LASTEXITCODE

Start-Sleep -Seconds 1
$wv = Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*yourust*t0-webview*' }
$leftCookies = Get-ChildItem -Path "$env:LOCALAPPDATA\yourust" -Filter "t0-temp-cookies-*.txt" -ErrorAction SilentlyContinue
$summary = @(
    ""
    "=== Post-run Verification ==="
    "Exit code: $exitCode"
    "Remaining app msedgewebview2 processes: $(@($wv).Count)"
    "Remaining temp cookie files: $(@($leftCookies).Count)"
)
$summary | Tee-Object -FilePath $LogPath -Append
exit $exitCode

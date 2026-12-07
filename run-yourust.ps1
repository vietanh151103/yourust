$ErrorActionPreference = "Stop"
$BinDir = Join-Path $PSScriptRoot "bin"
$ExePath = Join-Path $PSScriptRoot "target\release\yourust.exe"

if (-not (Test-Path $ExePath)) {
    Write-Error "Binary not found: $ExePath. Run 'cargo build --release' first."
}

$env:PATH = "$BinDir;$env:PATH"
& $ExePath @args

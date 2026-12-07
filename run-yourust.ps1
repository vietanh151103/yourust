param(
    [switch]$Build,
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$AppArgs
)

$ErrorActionPreference = "Stop"
$BinDir = Join-Path $PSScriptRoot "bin"
$ExePath = Join-Path $PSScriptRoot "target\release\yourust.exe"

if ($Build) {
    $CargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
    if ($CargoCmd) {
        $CargoExe = $CargoCmd.Source
    } else {
        $CargoExe = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe"
    }

    if (-not (Test-Path $CargoExe)) {
        Write-Error "cargo.exe not found in PATH or at $CargoExe."
    }

    & $CargoExe build --release --workspace --offline
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }
}

if (-not (Test-Path $ExePath)) {
    Write-Error "Binary not found: $ExePath. Run '.\run-yourust.ps1 -Build' first."
}

$env:PATH = "$BinDir;$env:PATH"
& $ExePath @AppArgs

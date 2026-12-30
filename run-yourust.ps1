param(
    [switch]$Build,
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$AppArgs
)

$ErrorActionPreference = "Stop"
$BinDir = Join-Path $PSScriptRoot "bin"
$ExePath = Join-Path $PSScriptRoot "target\release\yourust.exe"

if ($Build) {
    $tc = Join-Path $env:USERPROFILE ".rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin"
    $tools = Join-Path $PSScriptRoot "target\tools"
    $w64 = Join-Path $tools "w64devkit\bin"
    $ld = Join-Path $tools "ld.exe"
    $dlltool = Join-Path $tools "llvm-dlltool.exe"
    if ((Test-Path $tc) -and (Test-Path $ld) -and (Test-Path $dlltool)) {
        $env:PATH = "$BinDir;$tools;$w64;$tc;$env:PATH"
        $env:RUSTFLAGS = "-C linker=$ld -C dlltool=$dlltool -C link-self-contained=yes"
    }

    $CargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
    if ($CargoCmd) {
        $CargoExe = $CargoCmd.Source
    } else {
        $CargoExe = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe"
    }

    if (-not (Test-Path $CargoExe)) {
        Write-Error "cargo.exe not found in PATH or at $CargoExe."
    }

    & $CargoExe build --release -p yourust --offline
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }
}

if (-not (Test-Path $ExePath)) {
    Write-Error "Binary not found: $ExePath. Run '.\run-yourust.ps1 -Build' first."
}

$env:PATH = "$BinDir;$env:PATH"
& $ExePath @AppArgs

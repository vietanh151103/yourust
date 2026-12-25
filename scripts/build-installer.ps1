param(
    [switch]$SkipAppBuild,
    [ValidateSet("Auto", "Inno", "Native")]
    [string]$Mode = "Auto",
    [string]$IsccPath = "",
    [string]$DistDir = "dist\yourust-win-x64",
    [string]$OutExe = "dist\YouRust-Setup-x64.exe"
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
Push-Location $Root

function Find-Iscc {
    param([string]$ExplicitPath)

    $candidates = @()
    if (-not [string]::IsNullOrWhiteSpace($ExplicitPath)) {
        $candidates += $ExplicitPath
    }
    $cmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($cmd) {
        $candidates += $cmd.Source
    }
    $candidates += @(
        "$env:ProgramFiles\Inno Setup 7\ISCC.exe",
        "${env:ProgramFiles(x86)}\Inno Setup 7\ISCC.exe",
        "$env:LOCALAPPDATA\Programs\Inno Setup 7\ISCC.exe",
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
    )
    foreach ($key in @(
        "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*",
        "HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*",
        "HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*"
    )) {
        Get-ItemProperty $key -ErrorAction SilentlyContinue |
            Where-Object { $_.DisplayName -like "*Inno Setup*" -and $_.InstallLocation } |
            ForEach-Object {
                $candidates += (Join-Path $_.InstallLocation "ISCC.exe")
            }
    }

    foreach ($p in ($candidates | Select-Object -Unique)) {
        if (-not [string]::IsNullOrWhiteSpace($p) -and (Test-Path $p)) {
            return (Resolve-Path $p).Path
        }
    }
    return $null
}

function Get-WorkspaceVersion {
    param([string]$CargoTomlPath)
    $content = Get-Content -Path $CargoTomlPath -Raw
    if ($content -match '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
        return $Matches[1]
    }
    return "0.1.0"
}

function Initialize-GnuBuildEnv {
    param([string]$WorkspaceRoot)

    $tc = Join-Path $env:USERPROFILE ".rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin"
    $tools = Join-Path $WorkspaceRoot "target\tools"
    $w64 = Join-Path $tools "w64devkit\bin"
    $ld = Join-Path $tools "ld.exe"
    $dlltool = Join-Path $tools "llvm-dlltool.exe"
    if ((Test-Path $tc) -and (Test-Path $ld) -and (Test-Path $dlltool)) {
        $desired = @((Join-Path $WorkspaceRoot "bin"), $tools)
        if (Test-Path $w64) {
            $desired += $w64
        }
        $desired += $tc
        $existing = @($env:PATH -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
        $filtered = @($existing | Where-Object { $desired -notcontains $_ })
        $env:PATH = (@($desired + $filtered) -join ';')
        $env:RUSTFLAGS = "-C linker=$ld -C dlltool=$dlltool -C link-self-contained=yes"
    }
}

try {
    $DistAbs = if ([System.IO.Path]::IsPathRooted($DistDir)) { $DistDir } else { Join-Path $Root $DistDir }
    $OutAbs = if ([System.IO.Path]::IsPathRooted($OutExe)) { $OutExe } else { Join-Path $Root $OutExe }

    if ((-not $SkipAppBuild) -or (-not (Test-Path (Join-Path $DistAbs "yourust-egui.exe")))) {
        Initialize-GnuBuildEnv -WorkspaceRoot $Root
        & (Join-Path $PSScriptRoot "package-release.ps1") -OutDir $DistDir
        if ($LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }
    }

    $ResolvedIscc = if ($Mode -eq "Native") { $null } else { Find-Iscc -ExplicitPath $IsccPath }
    if ($Mode -eq "Inno" -and -not $ResolvedIscc) {
        Write-Error "ISCC.exe not found. Please install Inno Setup 6/7 or pass -IsccPath."
    }
    $UseInno = ($null -ne $ResolvedIscc)

    $AppExe = Join-Path $DistAbs "yourust-egui.exe"
    $WebViewDll = Join-Path $DistAbs "WebView2Loader.dll"
    $ConfigFile = Join-Path $DistAbs "config.example.toml"
    $IconFile = Join-Path $Root "crates\yourust-egui\assets\icon\icon.ico"

    foreach ($req in @($AppExe, $WebViewDll, $ConfigFile, $IconFile)) {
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
    Copy-Item $WebViewDll (Join-Path $StageDir "WebView2Loader.dll")
    Copy-Item $ConfigFile (Join-Path $StageDir "config.example.toml")
    Copy-Item $IconFile (Join-Path $StageDir "yourust.ico")

    $UninstallNote = if ($UseInno) {
        "- De go cai dat: dung Windows Settings -> Installed Apps -> YouRust`r`n  hoac chay unins000.exe trong thu muc nay."
    } else {
        "- De go cai dat: dung Windows Settings -> Installed Apps -> YouRust`r`n  hoac chay Uninstall-YouRust.exe --uninstall trong thu muc nay."
    }

    $ReadmeTxt = @"
YouRust - Ung dung nghe nhac YouTube Music native, nhe cho Windows.
Du an ca nhan, khong lien ket voi YouTube/Google (Not affiliated with YouTube or Google).

THU MUC CAI DAT:
- Chay yourust-egui.exe hoac shortcut YouRust tren Desktop / Start Menu.
- Phat am thanh/video native qua Windows Media Foundation + WASAPI (chi can WebView2Loader.dll di kem).
$UninstallNote
- Du lieu nguoi dung (%LOCALAPPDATA%\yourust va %APPDATA%\yourust) duoc giu lai khi go cai dat.
"@
    Set-Content -Path (Join-Path $StageDir "README.txt") -Value $ReadmeTxt -Encoding UTF8

    $hashLines = Get-ChildItem $StageDir -File | Sort-Object Name | ForEach-Object {
        $h = (Get-FileHash -Path $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        "$h  $($_.Name)"
    }
    Set-Content -Path (Join-Path $StageDir "SHA256SUMS.txt") -Value $hashLines -Encoding UTF8

    $OutParent = Split-Path -Parent $OutAbs
    if ($OutParent) {
        New-Item -ItemType Directory -Force -Path $OutParent | Out-Null
    }
    if (Test-Path $OutAbs) {
        Remove-Item -Force $OutAbs
    }

    if ($UseInno) {
        $IssFile = Join-Path $Root "installer\yourust.iss"
        if (-not (Test-Path $IssFile)) {
            Write-Error "Missing Inno Setup script: $IssFile"
        }
        $AppVersion = Get-WorkspaceVersion -CargoTomlPath (Join-Path $Root "Cargo.toml")
        $OutBaseFilename = [System.IO.Path]::GetFileNameWithoutExtension($OutAbs)
        $OutDirArg = if ($OutParent) { $OutParent } else { $Root }

        Write-Host ("Building Windows installer via Inno Setup: {0}" -f $ResolvedIscc)
        & $ResolvedIscc `
            "/DMyAppVersion=$AppVersion" `
            "/DStageDir=$StageDir" `
            "/DOutDir=$OutDirArg" `
            "/DOutBaseFilename=$OutBaseFilename" `
            "/DIconFile=$IconFile" `
            $IssFile
        if ($LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }
    }
    else {
        Initialize-GnuBuildEnv -WorkspaceRoot $Root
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
        if (-not (Test-Path $StubExe)) {
            Write-Error "Missing required installer input: $StubExe"
        }

        $PayloadZip = Join-Path $WorkDir "payload.zip"
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [System.IO.Compression.ZipFile]::CreateFromDirectory(
            $StageDir,
            $PayloadZip,
            [System.IO.Compression.CompressionLevel]::Optimal,
            $false
        )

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
        Write-Host ("Stub size:         {0:N0} bytes" -f $stubBytes.Length)
        Write-Host ("Payload ZIP size:  {0:N0} bytes" -f $zipBytes.Length)
    }

    $InstallerItem = Get-Item $OutAbs
    $InstallerHash = (Get-FileHash -Path $OutAbs -Algorithm SHA256).Hash.ToLowerInvariant()
    $SumOut = [System.IO.Path]::ChangeExtension($OutAbs, ".sha256.txt")
    Set-Content -Path $SumOut -Value "$InstallerHash  $($InstallerItem.Name)" -Encoding UTF8

    Remove-Item -Recurse -Force $WorkDir

    Write-Host ("Created installer: {0} ({1:N0} bytes)" -f $InstallerItem.FullName, $InstallerItem.Length)
    Write-Host ("Installer SHA-256: {0}" -f $InstallerHash)
}
finally {
    Pop-Location
}

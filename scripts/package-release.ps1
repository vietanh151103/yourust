param(
    [switch]$SkipBuild,
    [switch]$Zip,
    [string]$OutDir = "dist\yourust-win-x64"
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
Push-Location $Root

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
    if (-not $SkipBuild) {
        Initialize-GnuBuildEnv -WorkspaceRoot $Root
        $CargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
        $CargoExe = if ($CargoCmd) { $CargoCmd.Source } else { Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe" }
        if (-not (Test-Path $CargoExe)) {
            Write-Error "cargo.exe not found in PATH or at $CargoExe."
        }
        & $CargoExe build --release -p yourust --offline
        if ($LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }
    }

    $AppExeSrc = Join-Path $Root "target\release\yourust.exe"
    $WebViewSrc = Join-Path $Root "bin\WebView2Loader.dll"
    $ConfigSrc = Join-Path $Root "config.example.toml"

    $required = @($AppExeSrc, $WebViewSrc, $ConfigSrc)

    foreach ($req in $required) {
        if (-not (Test-Path $req)) {
            Write-Error "Missing required package input: $req"
        }
    }

    $Dest = if ([System.IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $Root $OutDir }
    if (Test-Path $Dest) {
        Remove-Item -Recurse -Force $Dest
    }
    New-Item -ItemType Directory -Force -Path $Dest | Out-Null

    Copy-Item $AppExeSrc (Join-Path $Dest "yourust.exe")
    Copy-Item $WebViewSrc (Join-Path $Dest "WebView2Loader.dll")
    Copy-Item $ConfigSrc (Join-Path $Dest "config.example.toml")

    $ReadmeTxt = @"
YouRust - Ung dung nghe nhac YouTube Music native, nhe cho Windows.
Du an ca nhan, khong lien ket voi YouTube/Google (Not affiliated with YouTube or Google).

CACH CHAY:
1. Chay truc tiep file yourust.exe (phat am thanh/video da nen tang qua rodio + symphonia + openh264,
   tren Windows chi can WebView2Loader.dll di kem canh exe).
2. Neu muon tuy chinh cau hinh: doi ten config.example.toml thanh config.toml dat canh yourust.exe
   hoac trong %APPDATA%\yourust\config.toml.
3. Bam X: Thu xuong khay he thong (khi bat trong Cai dat -> Chung). Chuot phai icon khay de dieu khien hoac Thoat.
"@
    Set-Content -Path (Join-Path $Dest "README.txt") -Value $ReadmeTxt -Encoding UTF8

    $hashLines = Get-ChildItem $Dest -File | Sort-Object Name | ForEach-Object {
        $h = (Get-FileHash -Path $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        "$h  $($_.Name)"
    }
    Set-Content -Path (Join-Path $Dest "SHA256SUMS.txt") -Value $hashLines -Encoding UTF8

    Write-Host "Packaged portable YouRust at: $Dest"
    Get-ChildItem $Dest -File | Sort-Object Name | ForEach-Object {
        Write-Host ("  {0,-22} {1,12:N0} bytes" -f $_.Name, $_.Length)
    }

    if ($Zip) {
        $ZipPath = "$Dest.zip"
        if (Test-Path $ZipPath) {
            Remove-Item -Force $ZipPath
        }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [System.IO.Compression.ZipFile]::CreateFromDirectory(
            $Dest,
            $ZipPath,
            [System.IO.Compression.CompressionLevel]::Optimal,
            $true
        )
        $zf = Get-Item $ZipPath
        Write-Host ("Created ZIP: {0} ({1:N0} bytes)" -f $zf.FullName, $zf.Length)
    }
}
finally {
    Pop-Location
}

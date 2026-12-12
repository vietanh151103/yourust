param(
    [switch]$SkipBuild,
    [switch]$Zip,
    [string]$OutDir = "dist\yourust-win-x64"
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
Push-Location $Root

try {
    if (-not $SkipBuild) {
        $CargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
        $CargoExe = if ($CargoCmd) { $CargoCmd.Source } else { Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe" }
        if (-not (Test-Path $CargoExe)) {
            Write-Error "cargo.exe not found in PATH or at $CargoExe."
        }
        & $CargoExe build --release --workspace --offline
        if ($LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }
    }

    $ExeSrc = Join-Path $Root "target\release\yourust.exe"
    $EguiExeSrc = Join-Path $Root "target\release\yourust-egui.exe"
    $MpvSrc = Join-Path $Root "bin\libmpv-2.dll"
    $WebViewSrc = Join-Path $Root "bin\WebView2Loader.dll"
    $YtDlpSrc = Join-Path $Root "bin\yt-dlp.exe"
    $ConfigSrc = Join-Path $Root "config.example.toml"

    foreach ($req in @($ExeSrc, $EguiExeSrc, $MpvSrc, $WebViewSrc, $YtDlpSrc, $ConfigSrc)) {
        if (-not (Test-Path $req)) {
            Write-Error "Missing required package input: $req"
        }
    }

    $Dest = if ([System.IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $Root $OutDir }
    if (Test-Path $Dest) {
        Remove-Item -Recurse -Force $Dest
    }
    New-Item -ItemType Directory -Force -Path $Dest | Out-Null

    Copy-Item $ExeSrc (Join-Path $Dest "yourust.exe")
    Copy-Item $EguiExeSrc (Join-Path $Dest "yourust-egui.exe")
    Copy-Item $MpvSrc (Join-Path $Dest "libmpv-2.dll")
    Copy-Item $WebViewSrc (Join-Path $Dest "WebView2Loader.dll")
    Copy-Item $YtDlpSrc (Join-Path $Dest "yt-dlp.exe")
    Copy-Item $ConfigSrc (Join-Path $Dest "config.example.toml")

    $ReadmeTxt = @"
YouRust - Ung dung nghe nhac YouTube Music native, nhe cho Windows.
Du an ca nhan, khong lien ket voi YouTube/Google (Not affiliated with YouTube or Google).

CACH CHAY:
1. Chay truc tiep file yourust.exe (thu muc nay da co san libmpv-2.dll, WebView2Loader.dll, yt-dlp.exe).
   Luu y: Can cai san Node.js tren may neu phat nhac kem cookie.
2. Neu muon tuy chinh cau hinh: doi ten config.example.toml thanh config.toml dat canh yourust.exe
   hoac trong %APPDATA%\yourust\config.toml.
3. Phim tat toan cuc:
   - Ctrl+Shift+Space: Phat / Tam dung
   - Ctrl+Shift+Right: Bai tiep
   - Ctrl+Shift+Left: Bai truoc
   - Bam X: Thu xuong khay he thong (nhac van phat). Chuot phai icon khay de mo Mini player hoac Thoat.
4. Cap nhat yt-dlp khi YouTube doi:
   .\yourust.exe --check-yt-dlp-update
   .\yourust.exe --update-yt-dlp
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

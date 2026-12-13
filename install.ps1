# Omni Agent — 1-Line Windows Installer (PowerShell)
# Usage: irm https://raw.githubusercontent.com/NourAnisa/omni-agent/main/install.ps1 | iex
$ErrorActionPreference = "Stop"

Write-Host ""
Write-Host "==============================================" -ForegroundColor Cyan
Write-Host "   Omni Agent — Unified Rust AI Installer" -ForegroundColor Cyan
Write-Host "==============================================" -ForegroundColor Cyan
Write-Host ""

$repo = "NourAnisa/omni-agent"
$headers = @{ "User-Agent" = "OmniAgent-Installer"; "Accept" = "application/vnd.github+json" }

Write-Host "[1/4] Mengecek rilis terbaru dari GitHub ($repo)..." -ForegroundColor Yellow
$rel = Invoke-RestMethod -Uri "https://api.github.com/repos/$repo/releases/latest" -Headers $headers -TimeoutSec 15
$tag = $rel.tag_name
Write-Host "      Versi terbaru ditemukan: $tag" -ForegroundColor Green

$setupAsset = $rel.assets | Where-Object { $_.name -like "OmniAgent-Setup-*.exe" } | Select-Object -First 1
if (-not $setupAsset) {
    $setupAsset = $rel.assets | Where-Object { $_.name -eq "OmniAgent.exe" } | Select-Object -First 1
}
if (-not $setupAsset) {
    throw "File installer tidak ditemukan pada rilis $tag."
}

$tmpDir = Join-Path $env:TEMP "OmniAgentInstall"
New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null
$destFile = Join-Path $tmpDir $setupAsset.name

Write-Host "[2/4] Mengunduh $($setupAsset.name) ($([math]::Round($setupAsset.size / 1MB, 2)) MB)..." -ForegroundColor Yellow
Invoke-WebRequest -Uri $setupAsset.browser_download_url -OutFile $destFile -UseBasicParsing

# Optional SHA-256 verification if SHA256SUMS.txt is attached to the release
$sumAsset = $rel.assets | Where-Object { $_.name -eq "SHA256SUMS.txt" } | Select-Object -First 1
if ($sumAsset) {
    Write-Host "[3/4] Memverifikasi keaslian file (SHA-256)..." -ForegroundColor Yellow
    $sumsText = (Invoke-WebRequest -Uri $sumAsset.browser_download_url -UseBasicParsing).Content
    $expectedLine = ($sumsText -split "`n") | Where-Object { $_ -match [regex]::Escape($setupAsset.name) } | Select-Object -First 1
    if ($expectedLine) {
        $expectedHash = ($expectedLine.Trim() -split "\s+")[0].ToLower()
        $actualHash = (Get-FileHash -Path $destFile -Algorithm SHA256).Hash.ToLower()
        if ($actualHash -ne $expectedHash) {
            Remove-Item $destFile -Force -ErrorAction SilentlyContinue
            throw "Verifikasi SHA-256 GAGAL! File dibatalkan demi keamanan."
        }
        Write-Host "      SHA-256 terverifikasi cocok: $($actualHash.Substring(0, 16))..." -ForegroundColor Green
    }
} else {
    Write-Host "[3/4] Melewati cek SHA-256 (file checksum tidak tersedia)." -ForegroundColor DarkGray
}

Write-Host "[4/4] Membuka wizard installasi Omni Agent $tag..." -ForegroundColor Yellow
Start-Process -FilePath $destFile
Write-Host ""
Write-Host "Selesai! Ikuti wizard Next -> Install -> Finish untuk memasang Omni Agent." -ForegroundColor Green
Write-Host "Tips: Setelah terpasang, tekan Alt+Space kapan saja untuk memanggil Omni Agent." -ForegroundColor Cyan
Write-Host ""

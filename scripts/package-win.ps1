<#
.SYNOPSIS
  Builds, verifies, and packages the standalone native Rust Latch executable for Windows.
#>
param(
  [string]$OutDir = "dist",
  [switch]$SkipTests
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Push-Location $RepoRoot

try {
  $cargoToml = Get-Content "Cargo.toml" -Raw
  $verMatch = [regex]::Match($cargoToml, 'version\s*=\s*"([^"]+)"')
  $version = if ($verMatch.Success) { $verMatch.Groups[1].Value } else { "0.1.0" }

  Write-Host "[1/4] Building release latch-desktop.exe (v$version)..." -ForegroundColor Cyan
  cargo build --release -p latch-desktop
  if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }

  if (-not $SkipTests) {
    Write-Host "[2/4] Running Rust workspace tests..." -ForegroundColor Cyan
    cargo test --workspace
    if ($LASTEXITCODE -ne 0) { throw "cargo test failed ($LASTEXITCODE)" }
  }

  $srcExe = (Resolve-Path "target\release\latch-desktop.exe").Path
  Write-Host "[3/4] Verifying --smoke-test on release binary..." -ForegroundColor Cyan
  $tmpOut = Join-Path $env:TEMP "latch-pkg-smoke-out.txt"
  $tmpErr = Join-Path $env:TEMP "latch-pkg-smoke-err.txt"
  Remove-Item $tmpOut,$tmpErr -ErrorAction SilentlyContinue
  $sp = Start-Process -FilePath $srcExe -ArgumentList "--smoke-test" -PassThru -RedirectStandardOutput $tmpOut -RedirectStandardError $tmpErr
  $null = $sp.Handle
  if (-not $sp.WaitForExit(15000)) {
    $sp.Kill()
    throw "--smoke-test timed out"
  }
  $smokeJson = if (Test-Path $tmpOut) { Get-Content $tmpOut -Raw } else { "" }
  if ($sp.ExitCode -ne 0) {
    Write-Host $smokeJson
    if (Test-Path $tmpErr) { Get-Content $tmpErr }
    throw "--smoke-test failed with exit $($sp.ExitCode)"
  }
  Write-Host $smokeJson.Trim()

  Write-Host "[4/4] Packaging standalone artifacts into $OutDir..." -ForegroundColor Cyan
  $destDir = Join-Path $RepoRoot $OutDir
  New-Item -ItemType Directory -Force -Path $destDir | Out-Null

  $portableName = "Latch-$version-win-x64.exe"
  $plainExe = Join-Path $destDir "Latch.exe"
  $portableExe = Join-Path $destDir $portableName
  foreach ($targetPath in @($plainExe, $portableExe)) {
    try {
      Copy-Item $srcExe $targetPath -Force
    } catch {
      # Windows allows renaming a running executable aside so the updated binary lands cleanly
      $prevPath = "$targetPath.prev"
      Remove-Item $prevPath -Force -ErrorAction SilentlyContinue
      if (Test-Path $targetPath) {
        Move-Item $targetPath $prevPath -Force
      }
      Copy-Item $srcExe $targetPath -Force
    }
  }

  $verInfo = (Get-Item $plainExe).VersionInfo
  $sizeMb = (Get-Item $plainExe).Length / 1MB
  $hash = (Get-FileHash -Algorithm SHA256 $portableExe).Hash.ToLowerInvariant()
  "$hash  $portableName" | Set-Content -Encoding Ascii (Join-Path $destDir "SHA256SUMS.txt")

  Write-Host ""
  Write-Host "Packaged successfully:" -ForegroundColor Green
  Write-Host ("  Binary:   {0} ({1:N2} MB)" -f $portableExe, $sizeMb)
  Write-Host ("  Product:  {0} v{1}" -f $verInfo.ProductName, $verInfo.ProductVersion)
  Write-Host ("  SHA-256:  {0}" -f $hash)
} finally {
  Pop-Location
}

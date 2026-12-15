param(
    [string]$Version = "",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

$RootDir = Split-Path -Parent $PSScriptRoot
Set-Location $RootDir

if (-not $Version) {
    if ($env:VERSION) {
        $Version = $env:VERSION.TrimStart('v')
    } else {
        $cargo = Get-Content -Raw (Join-Path $RootDir "Cargo.toml")
        if ($cargo -match '(?ms)\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
            $Version = $Matches[1]
        } else {
            $Version = "0.0.1"
        }
    }
} else {
    $Version = $Version.TrimStart('v')
}

Write-Host "==> Packaging Gitty v$Version for Windows (x64)..."

if (-not $SkipBuild) {
    cargo build --release --bin gitty-gui --bin gitty
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

$DistDir = Join-Path $RootDir "dist"
$StageDir = Join-Path $DistDir "windows-stage"
if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

$GuiBin = Join-Path $RootDir "target\release\gitty-gui.exe"
$CliBin = Join-Path $RootDir "target\release\gitty.exe"
if (-not (Test-Path $GuiBin)) { throw "Missing $GuiBin" }
if (-not (Test-Path $CliBin)) { throw "Missing $CliBin" }

Copy-Item $GuiBin (Join-Path $StageDir "Gitty.exe")
Copy-Item $CliBin (Join-Path $StageDir "gitty.exe")

# Smoke-test CLI binary before packaging
Write-Host "==> Smoke-testing gitty.exe CLI..."
& (Join-Path $StageDir "gitty.exe") --version
if ($LASTEXITCODE -ne 0) { throw "gitty.exe --version failed" }
& (Join-Path $StageDir "gitty.exe") --help | Out-Null
if ($LASTEXITCODE -ne 0) { throw "gitty.exe --help failed" }

# 1. Portable ZIP
$ZipName = "Gitty-v$Version-windows-x64-portable.zip"
$ZipPath = Join-Path $DistDir $ZipName
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
Compress-Archive -Path (Join-Path $StageDir "*") -DestinationPath $ZipPath -CompressionLevel Optimal
$ZipHash = (Get-FileHash -Algorithm SHA256 $ZipPath).Hash.ToLower()
Set-Content -NoNewline -Path "$ZipPath.sha256" -Value "$ZipHash  $ZipName`n"

# 2. Inno Setup Installer (.exe)
$Iscc = Get-Command iscc -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source
if (-not $Iscc) {
    $DefaultIscc = "C:\Program Files (x86)\Inno Setup 6\ISCC.exe"
    if (Test-Path $DefaultIscc) { $Iscc = $DefaultIscc }
}
if (-not $Iscc) {
    throw "Inno Setup compiler (ISCC.exe) not found. Install Inno Setup 6 or add it to PATH."
}

$IssPath = Join-Path $RootDir "scripts\gitty.iss"
Write-Host "==> Building Windows installer with $Iscc..."
& $Iscc "/DAppVersion=$Version" "/DStageDir=$StageDir" "/DOutputDir=$DistDir" $IssPath
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$SetupName = "Gitty-v$Version-windows-x64-setup.exe"
$SetupPath = Join-Path $DistDir $SetupName
if (-not (Test-Path $SetupPath)) { throw "Expected installer not found at $SetupPath" }
$SetupHash = (Get-FileHash -Algorithm SHA256 $SetupPath).Hash.ToLower()
Set-Content -NoNewline -Path "$SetupPath.sha256" -Value "$SetupHash  $SetupName`n"

Write-Host "==> Windows artifacts created:"
Get-ChildItem $DistDir -Filter "Gitty-v$Version-windows-*" | Format-Table Name, Length

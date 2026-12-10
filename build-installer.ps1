# Builds PhotoSort and its setup program:  .\build-installer.ps1
# Needs Rust (cargo) and the mpv player in dist\mpv (mpv.exe and d3dcompiler_43.dll), see README.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

cargo build --release -p photosort
if ($LASTEXITCODE) { exit 1 }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item "$target\release\photosort.exe" dist\photosort.exe -Force
if (-not (Test-Path dist\mpv\mpv.exe)) {
    throw 'dist\mpv\mpv.exe is missing. Put a 64-bit Windows build of mpv in dist\mpv first.'
}

cargo build --release -p photosort-setup
if ($LASTEXITCODE) { exit 1 }
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
Copy-Item "$target\release\photosort-setup.exe" "dist\PhotoSort-Setup-$version.exe" -Force
"Built dist\PhotoSort-Setup-$version.exe"

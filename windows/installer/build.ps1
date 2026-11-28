# Builds Sill-Setup-<version>.exe (installer\Output): the static host, the app (self-contained,
# trimmed, ReadyToRun), README and notices, compiled by Inno Setup 6.
#
#   powershell -ExecutionPolicy Bypass -File windows\installer\build.ps1
#
# Needs: Rust (cargo), the .NET 8 SDK, CMake (libopus; `python -m pip install --user cmake` is
# found too) and Inno Setup 6 (`winget install JRSoftware.InnoSetup --scope user`).
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$windows = Split-Path -Parent $here
$stage = Join-Path $here 'stage'

$iscc = @("$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe") |
    Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 not found: winget install JRSoftware.InnoSetup --scope user' }
if (-not (Get-Command cmake -ErrorAction SilentlyContinue) -and -not $env:CMAKE) {
    $dir = & python -c "import cmake; print(cmake.CMAKE_BIN_DIR)" 2>$null
    if ($dir) { $env:CMAKE = Join-Path $dir 'cmake.exe' }
}

$version = (Select-String -Path (Join-Path $windows 'host\Cargo.toml') -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
Write-Host "Sill $version"

Push-Location $windows
try {
    $env:RUSTFLAGS = '-C target-feature=+crt-static'
    cargo build -p sill-host -p sill-view --release --locked
    if ($LASTEXITCODE) { throw 'cargo build failed' }
} finally { Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue; Pop-Location }

if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force (Join-Path $stage 'app') | Out-Null
dotnet publish (Join-Path $windows 'app\Sill\Sill.csproj') -c Release -r win-x64 --self-contained -o (Join-Path $stage 'app') --nologo -v q
if ($LASTEXITCODE) { throw 'dotnet publish failed' }
Copy-Item (Join-Path $windows 'target\release\sill-host.exe') $stage
Copy-Item (Join-Path $windows 'target\release\sill-view.exe') $stage
Copy-Item (Join-Path $here 'README.txt') $stage
Copy-Item (Join-Path $windows 'THIRD_PARTY_NOTICES.md') $stage

& $iscc /Q "/DStage=$stage" "/DAppVersion=$version" (Join-Path $here 'Sill.iss')
if ($LASTEXITCODE) { throw 'Inno Setup failed' }
Get-Item (Join-Path $here "Output\Sill-Setup-$version.exe") | Select-Object Name, @{n='MB'; e={[math]::Round($_.Length / 1MB, 1)}}

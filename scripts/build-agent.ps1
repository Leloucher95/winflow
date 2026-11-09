# Builds winflow-agent and copies it where Tauri expects the sidecar (bundle.externalBin):
# apps/desktop/src-tauri/binaries/winflow-agent-<target-triple>.exe
# -Configuration debug is used by `pnpm tauri dev` and by `cargo test` (tauri-build checks the sidecar exists).
param(
  [ValidateSet('release', 'debug')]
  [string]$Configuration = 'release'
)
$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '..')
$triple = 'x86_64-pc-windows-msvc'

Push-Location $root
try {
  if ($Configuration -eq 'release') {
    cargo build -p winflow-agent --release
  } else {
    cargo build -p winflow-agent
  }
  if ($LASTEXITCODE -ne 0) { throw "cargo build a echoue ($LASTEXITCODE)" }

  $source = Join-Path $root "target\$Configuration\winflow-agent.exe"
  $binaries = Join-Path $root 'apps\desktop\src-tauri\binaries'
  New-Item -ItemType Directory -Force -Path $binaries | Out-Null
  Copy-Item -Force $source (Join-Path $binaries "winflow-agent-$triple.exe")
  Write-Host "Agent copie dans $binaries"
} finally {
  Pop-Location
}

[CmdletBinding()]
param([switch]$SkipInstaller)
$ErrorActionPreference='Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)
. "$PSScriptRoot\env.ps1"
pnpm build
if ($LASTEXITCODE) {throw 'Ошибка сборки интерфейса'}
cargo build --manifest-path src-tauri/Cargo.toml --release --locked --features custom-protocol
if ($LASTEXITCODE) {throw 'Ошибка сборки приложения'}
node scripts/notices.mjs
if ($LASTEXITCODE) {throw 'Ошибка подготовки лицензий'}
if(!$SkipInstaller){& "$PSScriptRoot\package.ps1"}



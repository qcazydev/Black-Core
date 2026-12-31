$ErrorActionPreference='Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)
. "$PSScriptRoot\env.ps1"
$old=$env:TAURI_CONFIG
try {
 $env:TAURI_CONFIG='{"identifier":"dev.qcazy.blackcore.test"}'
 pnpm build
 if($LASTEXITCODE){throw 'UI build failed'}
 cargo build --locked --manifest-path src-tauri/Cargo.toml --features custom-protocol
 if($LASTEXITCODE){throw 'Native build failed'}
 node tests/desktop.mjs
 if($LASTEXITCODE){throw 'Native test failed'}
}finally{$env:TAURI_CONFIG=$old}


param([switch]$CpuOnly)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$downloads = Join-Path $root '.local\downloads'
$runtimePath = Join-Path $root 'runtime'

function Expand-CheckedServer([string]$Archive, [string]$Sha256, [string]$Backend, [string[]]$Names) {
    $path = Join-Path $downloads $Archive
    if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $Sha256) { throw "SHA256 mismatch: $Archive" }
    $dir = Join-Path $runtimePath $Backend
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    tar.exe -xf $path -C $dir @Names
    if ($LASTEXITCODE) { throw "Extraction failed: $Archive" }
}
$server = 'ggml-base.dll','ggml-cpu-*.dll','ggml.dll','libomp.dll','LICENSE-LLVM-OpenMP','llama-common.dll','llama-server-impl.dll','llama-server.exe','llama.dll','mtmd.dll'
Expand-CheckedServer 'llama-b13865-bin-win-cpu-x64.zip' '0cb0d604dac80efab250e732999db5bae76eb84c82a18565495156c93eb76949' cpu $server
if (!$CpuOnly) {
    Expand-CheckedServer 'llama-b13865-bin-win-cuda-13.5-x64.zip' 'e20b229cb1dd8e68ad430b9405bda5dc6135025c86cd5b8f77eed545f4580f3c' cuda ($server + 'ggml-cuda.dll')
    Expand-CheckedServer 'cudart-llama-bin-win-cuda-13.5-x64.zip' 'c2bf4cc202bfbaaa7a0b75f5082457c3811326947bb216059b72839d844e9cba' cuda @('*.dll')
}
& (Join-Path $PSScriptRoot 'runtime-crt.ps1')

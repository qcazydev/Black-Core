param([switch]$TestModel, [switch]$OnlyModel)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$downloads = Join-Path $root '.local\downloads'
$models = Join-Path $root '.local\models'
New-Item -ItemType Directory -Force -Path $downloads,$models | Out-Null

function Get-VerifiedResource([string]$Url, [string]$Path, [string]$Sha256) {
    if (Test-Path -LiteralPath $Path) {
        if ((Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -eq $Sha256) {
            Write-Output "Already verified: $Path"
            return
        }
        throw "Unexpected existing file: $Path"
    }
    Write-Output "Downloading: $Path"
    curl.exe --proto '=https' --proto-redir '=https' -fLsS --retry 4 --connect-timeout 20 --speed-limit 512 --speed-time 45 -C - -o "$Path.partial" $Url
    if ($LASTEXITCODE) { throw "Download failed: $Url" }
    if ((Get-FileHash -LiteralPath "$Path.partial" -Algorithm SHA256).Hash -ne $Sha256) { throw "SHA256 mismatch: $Path.partial" }
    [IO.File]::Move("$Path.partial", $Path)
    Write-Output "Verified: $Path"
}

if (!$OnlyModel) {
    $base = 'https://github.com/ggml-org/llama.cpp/releases/download/b13865'
    $artifacts = [ordered]@{
        'llama-b13865-bin-win-cpu-x64.zip' = '0cb0d604dac80efab250e732999db5bae76eb84c82a18565495156c93eb76949'
        'llama-b13865-bin-win-cuda-13.5-x64.zip' = 'e20b229cb1dd8e68ad430b9405bda5dc6135025c86cd5b8f77eed545f4580f3c'
        'cudart-llama-bin-win-cuda-13.5-x64.zip' = 'c2bf4cc202bfbaaa7a0b75f5082457c3811326947bb216059b72839d844e9cba'
    }
    foreach ($entry in $artifacts.GetEnumerator()) {
        Get-VerifiedResource "$base/$($entry.Key)" (Join-Path $downloads $entry.Key) $entry.Value
    }
}
if ($TestModel -or $OnlyModel) {
    $url = 'https://huggingface.co/Qwen/Qwen3-1.7B-GGUF/resolve/90862c4b9d2787eaed51d12237eafdfe7c5f6077/Qwen3-1.7B-Q8_0.gguf'
    Get-VerifiedResource $url (Join-Path $models 'Qwen3-1.7B-Q8_0.gguf') '061b54daade076b5d3362dac252678d17da8c68f07560be70818cace6590cb1a'
}

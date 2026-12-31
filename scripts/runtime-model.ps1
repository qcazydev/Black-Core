param([ValidateSet('0.6B','1.7B','135M','CUDA','Server')] [string]$Size='0.6B', [ValidateRange(1,16)] [int]$Parallelism=10)
# PowerShell 7. Pinned GGUF and llama.cpp downloads.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if ($Size -eq '0.6B') {
    $revision = '23749fefcc72300e3a2ad315e1317431b06b590a'
    $sha = '9465e63a22add5354d9bb4b99e90117043c7124007664907259bd16d043bb031'
    $bytes = 639446688
} else {
    $revision = '90862c4b9d2787eaed51d12237eafdfe7c5f6077'
    $sha = '061b54daade076b5d3362dac252678d17da8c68f07560be70818cace6590cb1a'
    $bytes = 1834426016
}
$file = "Qwen3-$Size-Q8_0.gguf"
$url = "https://huggingface.co/Qwen/Qwen3-$Size-GGUF/resolve/$revision/$file"
$dest = Join-Path $root ".local\models\$file"
$partLength = 16MB
if ($Size -eq '135M') {
    $file = 'SmolLM2-135M-Instruct-Q4_K_M.gguf'
    $url="https://huggingface.co/bartowski/SmolLM2-135M-Instruct-GGUF/resolve/09816acd5d99df7be770d85ea30822623dab342c/$file"
    $dest=Join-Path $root ".local\models\$file"
    $sha='2e8040ceae7815abe0dcb3540b9995eaa1fa0d2ca9e797d0a635ae4433c68c2d'
    $bytes=105454432
} elseif ($Size -eq 'Server') {
    $file = 'llama-b13865-bin-win-cuda-13.5-x64.zip'
    $url = "https://github.com/ggml-org/llama.cpp/releases/download/b13865/$file"
    $dest = Join-Path $root ".local\downloads\$file"
    $partLength = 8MB
    $sha = 'e20b229cb1dd8e68ad430b9405bda5dc6135025c86cd5b8f77eed545f4580f3c'
    $bytes = 231362432
} elseif ($Size -eq 'CUDA') {
    $file = 'cudart-llama-bin-win-cuda-13.5-x64.zip'
    $url = "https://github.com/ggml-org/llama.cpp/releases/download/b13865/$file"
    $dest = Join-Path $root ".local\downloads\$file"
    $partLength = 8MB
    $sha = 'c2bf4cc202bfbaaa7a0b75f5082457c3811326947bb216059b72839d844e9cba'
    $bytes = 426314199
}
$folder = Join-Path $root ".local\downloads\$Size"
New-Item -ItemType Directory -Force -Path $folder,(Split-Path $dest -Parent) | Out-Null
if (Test-Path -LiteralPath $dest) {
    if ((Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash -ne $sha) { throw "File already exists: $dest" }
    return
}
$indexes = 0..([int][Math]::Ceiling($bytes/$partLength)-1)
if (Test-Path -LiteralPath "$dest.partial") {
    $prior=[IO.File]::OpenRead("$dest.partial")
    try {
        $buffer=New-Object byte[] $partLength
        foreach ($idx in $indexes) {
            $len=$prior.Read($buffer,0,$partLength)
            if ($len -ne $partLength) { break }
            $chunkName=Join-Path $folder "$idx.chunk"
            if (!(Test-Path -LiteralPath $chunkName)) { [IO.File]::WriteAllBytes($chunkName,$buffer) }
        }
    } finally { $prior.Dispose() }
}
$indexes | ForEach-Object -ThrottleLimit $Parallelism -Parallel {
    $ErrorActionPreference = 'Stop'
    $PSNativeCommandUseErrorActionPreference = $false
    $start = $_ * $using:partLength
    $end = [Math]::Min($using:bytes-1, $start+$using:partLength-1)
    $path = Join-Path $using:folder "$_.chunk"
    if ((Test-Path -LiteralPath $path) -and (Get-Item -LiteralPath $path).Length -eq $end-$start+1) { return }
    $existing = if (Test-Path -LiteralPath $path) { (Get-Item -LiteralPath $path).Length } else { 0 }
    $start+=$existing
    $errors=0
    while ($start -le $end) {
        $last = [math]::Min([long]$end,[long]$start+4MB-1)
        $scratch = Join-Path $using:folder "$_.range"
        [IO.File]::WriteAllBytes($scratch,[byte[]]@())
        $status = curl.exe --proto '=https' --proto-redir '=https' -fLs --connect-timeout 20 --max-time 90 --range "$start-$last" --max-filesize 4194304 -o $scratch -w '%{http_code}' $using:url
        $len = (Get-Item -LiteralPath $scratch).Length
        if ($status -eq '206' -and $len -gt 0 -and $len -le ($last-$start+1)) {
            $writer = [IO.File]::Open($path,[IO.FileMode]::Append,[IO.FileAccess]::Write)
            try { $writer.Write([IO.File]::ReadAllBytes($scratch),0,$len) } finally { $writer.Dispose() }
            $start+=$len
            $errors = 0
        } else {
            $errors++
            if ($errors -gt 8) {throw "Download failed: $path HTTP $status"}
            Start-Sleep -Seconds ([math]::Min(30,$errors*2))
        }
    }
    Write-Output "Part $_ ready"
}
$out = [IO.File]::Create("$dest.pending")
try {
    foreach ($index in $indexes) {
        $infile = [IO.File]::OpenRead((Join-Path $folder "$index.chunk"))
        try { $infile.CopyTo($out) } finally { $infile.Dispose() }
    }
} finally { $out.Dispose() }
if ((Get-FileHash -LiteralPath "$dest.pending" -Algorithm SHA256).Hash -ne $sha) { throw "SHA256 mismatch: $dest.pending" }
[IO.File]::Move("$dest.pending",$dest)
Write-Output "Verified: $dest"

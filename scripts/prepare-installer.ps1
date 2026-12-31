#requires -Version 7.0
param([switch]$Download)

# By default this script verifies only local files. It never executes the installers.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$tools = Join-Path $root '.local\tools'
$archive = Join-Path $tools 'nsis.zip'
$extract = Join-Path $tools 'nsis'
$webview = Join-Path $tools 'WebView2-x64.exe'

function Assert-PlainPath([string]$Path) {
    if (Test-Path -LiteralPath $Path) {
        $item = Get-Item -LiteralPath $Path -Force
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Unexpected reparse point: $Path"
        }
    }
}

function Assert-PinnedFile([string]$Path,[long]$Length,[string]$Hash) {
    Assert-PlainPath $Path
    $item = Get-Item -LiteralPath $Path
    if ($item.PSIsContainer -or $item.Length -ne $Length) {
        throw "Expected a $Length-byte file: $Path"
    }
    if ((Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ne $Hash) {
        throw "SHA-256 mismatch: $Path"
    }
}

function Get-PinnedFile([string]$Path,[string]$Url,[long]$Length,[string]$Hash) {
    Assert-PlainPath $Path
    if (Test-Path -LiteralPath $Path) {
        Assert-PinnedFile $Path $Length $Hash
        return
    }
    if (!$Download) {
        throw "Missing $Path. Run scripts\prepare-installer.ps1 -Download to fetch the pinned files."
    }
    $part = "$Path.partial"
    Assert-PlainPath $part
    $received = if (Test-Path -LiteralPath $part -PathType Leaf) { (Get-Item -LiteralPath $part).Length } else { 0 }
    $failures = 0
    $PSNativeCommandUseErrorActionPreference = $false
    while ($received -lt $Length) {
        # A retry starts at the last byte received. Never overwrite an existing final artifact.
        & curl.exe --disable --proto '=https' --proto-redir '=https' --location --fail --silent --show-error --connect-timeout 20 --speed-limit 512 --speed-time 45 --max-filesize $Length --continue-at - --output $part $Url
        $status = $LASTEXITCODE
        $now = if (Test-Path -LiteralPath $part -PathType Leaf) { (Get-Item -LiteralPath $part).Length } else { 0 }
        if ($now -le $received) {
            $failures++
            if ($failures -ge 5) { throw "Download stopped (curl $status): $Path" }
            Start-Sleep -Seconds (2*$failures)
        } else {
            $failures = 0
            $received = $now
        }
    }
    Assert-PinnedFile $part $Length $Hash
    [IO.File]::Move($part,$Path)
}

foreach ($dir in (Join-Path $root '.local'),$tools,$extract) { Assert-PlainPath $dir }
if ($Download) { [void][IO.Directory]::CreateDirectory($tools) }

Get-PinnedFile $archive 'https://github.com/tauri-apps/binary-releases/releases/download/nsis-3.13/nsis-3.13.zip' 2363925 'BA63DFFC4410EE89193E1CB5A41989991BD77C61068DA17E3156D136B7B0B3D8'
Get-PinnedFile $webview 'https://msedge.sf.dl.delivery.mp.microsoft.com/filestreamingservice/files/dce095bb-66f3-4fd6-b0f0-fe4592ee7bc4/MicrosoftEdgeWebView2RuntimeInstallerX64.exe' 295200992 '3676000D661EF2532B384D985C4E508862F3F7C0426A9E7C66895C28D9F0C8AC'

if ($Download) {
    $signature = Get-AuthenticodeSignature -LiteralPath $webview
    if ($signature.Status -ne 'Valid' -or
        $signature.SignerCertificate.GetNameInfo([Security.Cryptography.X509Certificates.X509NameType]::SimpleName,$false) -ne 'Microsoft Corporation') {
        throw "Expected a valid Microsoft Corporation signature. Status: $($signature.Status)"
    }
    if (!(Test-Path -LiteralPath (Join-Path $extract 'nsis-3.13'))) {
        [IO.Compression.ZipFile]::ExtractToDirectory($archive,$extract)
    }
}

# Verify the extracted toolchain against the pinned archive, including NSIS plugins and stubs.
if (!(Test-Path -LiteralPath $extract -PathType Container)) {
    throw 'Missing NSIS files. Run scripts\prepare-installer.ps1 -Download to prepare the toolchain.'
}
$zip = [IO.Compression.ZipFile]::OpenRead($archive)
$sha = [Security.Cryptography.SHA256]::Create()
try {
    $expected = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($entry in $zip.Entries) {
        if (!$entry.Name) { continue }
        $target = [IO.Path]::GetFullPath((Join-Path $extract $entry.FullName))
        if (!$target.StartsWith($extract+'\',[StringComparison]::OrdinalIgnoreCase)) {
            throw "Invalid archive entry: $($entry.FullName)"
        }
        [void]$expected.Add($target)
    }
    foreach ($item in (Get-ChildItem -LiteralPath $extract -Force -Recurse)) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Unexpected reparse point: $($item.FullName)"
        }
        if (!$item.PSIsContainer -and !$expected.Contains($item.FullName)) {
            throw "Unexpected file in NSIS directory: $($item.FullName)"
        }
    }
    foreach ($entry in $zip.Entries) {
        if (!$entry.Name) { continue }
        $stream = $entry.Open()
        try { $hash = [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-','') }
        finally { $stream.Dispose() }
        Assert-PinnedFile (Join-Path $extract $entry.FullName) $entry.Length $hash
    }
    Write-Output "Verified NSIS 3.13 ($($expected.Count) files), nsis.zip and WebView2 x64."
} finally {
    $sha.Dispose()
    $zip.Dispose()
}

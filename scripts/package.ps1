param([switch]$CheckSyntax)

# Packages an already compiled x64 application. No compiler, registry or network setup.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = Split-Path -Parent $PSScriptRoot
$compiler = Join-Path $root '.local\tools\nsis\nsis-3.13\makensis.exe'
$webview = Join-Path $root '.local\tools\WebView2-x64.exe'
$work = Join-Path $root '.local\package'
$installer = Join-Path $root 'installer'
$config = Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $root 'src-tauri\tauri.conf.json') | ConvertFrom-Json
$version = $config.version
if ($version -notmatch '^\d{1,5}\.\d{1,5}\.\d{1,5}$') { throw 'Expected a numeric product version x.y.z' }
if (!(Test-Path -LiteralPath $compiler -PathType Leaf)) { throw "NSIS 3.13 not found: $compiler" }
New-Item -Path $work -ItemType Directory -Force | Out-Null

function Assert-ReleaseFile([string]$Path) {
    $item = Get-Item -LiteralPath $Path
    if ($item.PSIsContainer -or $item.Length -le 0 -or $item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "Expected a regular, nonempty file: $Path"
    }
}

function Assert-X64Executable([string]$Path) {
    Assert-ReleaseFile $Path
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        if ($reader.ReadUInt16() -ne 0x5A4D) {throw "Invalid application image: $Path"}
        $reader.BaseStream.Position = 60
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw "Expected a Windows AMD64 executable: $Path"
        }
    } finally { $reader.Dispose() }
}

if (!$CheckSyntax) {
    # This mode is verification-only. Packaging cannot trigger a dependency download.
    & (Join-Path $PSScriptRoot 'prepare-installer.ps1')
    Assert-ReleaseFile $webview
    if ((Get-Item -LiteralPath $webview).Length -ne 295200992) {
        throw 'WebView2 x64 has the wrong size. Expected the full 295200992-byte standalone installer.'
    }
    $signature = Get-AuthenticodeSignature -LiteralPath $webview
    if ($signature.Status -ne 'Valid' -or
        $signature.SignerCertificate.GetNameInfo([Security.Cryptography.X509Certificates.X509NameType]::SimpleName,$false) -ne 'Microsoft Corporation') {
        throw "The WebView2 installer must have a valid Microsoft Corporation signature. Status: $($signature.Status)"
    }
    foreach ($path in 'src-tauri\target\release\black-core.exe','runtime\cpu\llama-server.exe','runtime\cuda\llama-server.exe') {
        Assert-X64Executable (Join-Path $root $path)
    }
    foreach ($lib in 'ggml-cuda.dll','cudart64_13.dll','cublas64_13.dll','cublasLt64_13.dll') {
        Assert-ReleaseFile (Join-Path $root "runtime\cuda\$lib")
    }
    foreach ($lib in 'ggml.dll','ggml-base.dll','llama.dll','llama-server-impl.dll','llama-common.dll','libomp.dll','LICENSE-LLVM-OpenMP','mtmd.dll','ggml-cpu-x64.dll','msvcp140.dll','vcruntime140.dll','vcruntime140_1.dll') {
        Assert-ReleaseFile (Join-Path $root "runtime\cpu\$lib")
        Assert-ReleaseFile (Join-Path $root "runtime\cuda\$lib")
    }
    foreach ($name in 'CUDA-13.5-EULA.txt','llama.cpp-MIT.txt','BlackCore-dependencies.txt','cpp-httplib.txt','jsonhpp-MIT.txt','rotate-bits.txt','sha256.txt','wuffs.txt','xxhash.txt','BlackCore-supplement.txt','webview2-rs-MIT.txt') {
        Assert-ReleaseFile (Join-Path $root "runtime\licenses\$name")
    }
}

$payload = [ordered]@{}
$folders = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
function Add-PackageFile([string]$Source,[string]$Destination) {
    foreach ($name in $Source,$Destination) {
        if ($name -match '[`"$*:<>?|!\r\n]' -or $name -match '(^|\\)\.{1,2}(\\|$)' -or [IO.Path]::IsPathRooted($name)) {
            throw "Unsupported installer path: $name"
        }
    }
    if ($payload.Contains($Destination)) {throw "Duplicate installer target: $Destination"}
    $file = Join-Path $root $Source
    if ($CheckSyntax -and !(Test-Path -LiteralPath $file -PathType Leaf)) {return}
    Assert-ReleaseFile $file
    $dir = [IO.Path]::GetDirectoryName($Destination)
    while ($dir) {
        [void]$folders.Add($dir)
        $dir = [IO.Path]::GetDirectoryName($dir)
    }
    $payload[$Destination] = @{Path=$Source}
}

Add-PackageFile 'src-tauri\target\release\black-core.exe' 'black-core.exe'
Add-PackageFile 'src-tauri\icons\icon.ico' 'icon.ico'
Add-PackageFile 'README.md' 'README.md'
Add-PackageFile 'CHANGELOG.md' 'CHANGELOG.md'
foreach ($name in 'mark.svg','native-chat.png','native-library.png','native-import.png','native-comparison.png','native-installed.png') {
    Add-PackageFile "docs\screens\$name" "docs\screens\$name"
}
foreach ($lib in 'msvcp140.dll','vcruntime140.dll','vcruntime140_1.dll') {
    if (Test-Path -LiteralPath (Join-Path $root "runtime\cpu\$lib")) {
        Add-PackageFile "runtime\cpu\$lib" $lib
    }
}
foreach ($dir in 'runtime\cpu','runtime\cuda','runtime\licenses','docs') {
    $fullPath = Join-Path $root $dir
    if ((Get-Item -LiteralPath $fullPath).Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "Reparse point not allowed: $dir"
    }
    $recursive = $dir -ne 'docs'
    $items = Get-ChildItem -LiteralPath $fullPath -Recurse:$recursive -Force | Sort-Object FullName
    foreach ($item in $items) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {throw "Reparse point: $item"}
        if ($item.PSIsContainer -or (!$recursive -and $item.Extension -ne '.md')) {continue}
        $relative = $item.FullName.Substring($root.Length+1)
        Add-PackageFile $relative $relative
    }
}

# Windows denies replacement and in-place edits while these handles are open.
# Several destinations share a source file. Release every handle on compiler errors.
$handles = @{}
function Get-PackageSourceSize([string]$Path) {
    if (!$handles.ContainsKey($Path)) {
        $handles[$Path] = [IO.File]::Open($Path, 'Open', 'Read', 'Read')
    }
    return $handles[$Path].Length
}

$guard = [IO.File]::Open((Join-Path $work 'build.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
try {
    try {
        if (!$CheckSyntax) { [void](Get-PackageSourceSize $webview) }
        # All install, rollback and uninstall operations use this same compile-time inventory.
        # A user-editable list in the destination is never evaluated by the uninstaller.
        $include = [Collections.Generic.List[string]]::new()
        $include.Add('!define BC_VERSION "'+$version+'"')
        $include.Add('!macro Payload action')
        $total = [long]0
        foreach ($dest in $payload.Keys) {
            $source = $payload[$dest]
            # Compute lengths from the same files that remain read-locked until NSIS exits.
            $source.Size = Get-PackageSourceSize (Join-Path $root $source.Path)
            $total += $source.Size
            $parent = [IO.Path]::GetDirectoryName($dest)
            if ($parent) {$parent = '\' + $parent}
            $argsLine = '"..\{0}" "{1}" "{2}" "{3}" {4}' -f $source.Path,$dest,$parent,[IO.Path]::GetFileName($dest),$source.Size
            $include.Add('  !insertmacro ${action} '+$argsLine)
        }
        $include.Add('!macroend')
        $include.Add('!macro Managed action')
        $include.Add('  !insertmacro Payload ${action}')
        $include.Add('  !insertmacro ${action} "" "Uninstall.exe" "" "Uninstall.exe" 0')
        $include.Add('!macroend')
        $include.Add('!macro Directories action')
        foreach ($folder in ($folders | Sort-Object Length, {$_})) {
            $include.Add('  !insertmacro ${action} "'+$folder+'"')
        }
        $include.Add('!macroend')
        $include.Add('!macro RemoveEmptyDirectories base')
        foreach ($folder in ($folders | Sort-Object Length, {$_} -Descending)) {
            $include.Add('  RMDir "${base}\'+$folder+'"')
        }
        $include.Add('!macroend')
        $include.Add('!define BC_SIZE_KB '+[Math]::Ceiling($total/1024))
        $manifest = Join-Path $work 'manifest.nsh'
        [IO.File]::WriteAllLines($manifest,$include,[Text.UTF8Encoding]::new($true))
        $params = @('/V3','/INPUTCHARSET','UTF8')
        if ($CheckSyntax) {$params += '/DBC_CHECK'}
        $params += (Join-Path $installer 'BlackCore.nsi')
        & $compiler @params
        if ($LASTEXITCODE) {throw "NSIS compilation failed ($LASTEXITCODE)"}
    } finally {
        foreach ($handle in $handles.Values) { $handle.Dispose() }
    }
    if ($CheckSyntax) {
        Write-Output 'NSIS syntax verified. No release produced.'
        return
    }
    $output = Join-Path $installer 'BlackCore-Setup-x64.exe'
    $built = Join-Path $work 'BlackCore-Setup-x64.exe'
    Assert-ReleaseFile $built
    # The nonempty build path is also a guard against a missing verification switch.
    # Run the final executable, including its own CRC and full staged-file checks.
    $verification = Start-Process -FilePath $built -ArgumentList "/S /VERIFY /D=$work" -WorkingDirectory $work -WindowStyle Hidden -PassThru -Wait
    if ($verification.ExitCode -ne 0) {
        throw "Staged installation check failed ($($verification.ExitCode)). Previous installer retained."
    }
    Write-Output "Verified extraction and lengths of $($payload.Count) files."
    [IO.File]::Move($built,$output,$true)
    Get-FileHash -LiteralPath $output -Algorithm SHA256
} finally {
    $guard.Dispose()
}

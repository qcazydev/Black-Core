param([string]$CrtDirectory)
$ErrorActionPreference = 'Stop'
$runtimePath = Join-Path (Split-Path -Parent $PSScriptRoot) 'runtime'
if (!$CrtDirectory) {
    $paths = @(
        "$env:ProgramFiles\Microsoft Visual Studio\*\*\VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT",
        "${env:ProgramFiles(x86)}\Microsoft Visual Studio\*\*\VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT"
    )
    $CrtDirectory = Get-ChildItem -Path $paths -Directory -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -notmatch 'Preview|debug_nonredist' } |
        Sort-Object -Descending -Property @{ Expression = { [version]$_.Parent.Parent.Name } } |
        Select-Object -First 1 -ExpandProperty FullName
}
if (!$CrtDirectory) { throw 'MSVC Redist x64 directory not found' }
foreach ($lib in 'msvcp140.dll','vcruntime140.dll','vcruntime140_1.dll') {
    $source = Join-Path $CrtDirectory $lib
    foreach ($backend in 'cpu','cuda') {
        $target = Join-Path $runtimePath $backend
        New-Item -ItemType Directory -Force -Path $target | Out-Null
        Copy-Item -LiteralPath $source -Destination $target -Force
    }
}
Write-Output "MSVC runtime copied from $CrtDirectory"

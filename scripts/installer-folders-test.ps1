#requires -Version 7.0
# Compile just the folder reservation function. Never run setup or access its registry keys.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = Split-Path -Parent $PSScriptRoot
$compiler = Join-Path $root '.local\tools\nsis\nsis-3.13\makensis.exe'
$include = Join-Path $root 'installer\WorkFolders.nsh'
if (!(Test-Path -LiteralPath $compiler -PathType Leaf)) { throw 'Prepare NSIS first.' }
if (!(Test-Path -LiteralPath $include -PathType Leaf)) { throw "Missing $include" }
$local = Get-Item -Force -LiteralPath (Join-Path $root '.local')
if ($local.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected .local link' }
$dir = Join-Path $local.FullName ('workfolders-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $dir | Out-Null
try {
    Copy-Item -LiteralPath $include -Destination $dir
    $runner = Join-Path $dir 'check.nsi'
    @'
Unicode true
Name "Black Core work folder test"
OutFile "check.exe"
SilentInstall silent
RequestExecutionLevel user
Var stage
Var backup
!include "WorkFolders.nsh"

!macro Reserve folder suffix code
  StrCpy $INSTDIR "$EXEDIR\${folder}"
  SetErrorLevel ${code}
  SetErrors
  Call ReserveWorkFolders
  IfErrors failed
  StrCmp $stage "$INSTDIR\.bc-stage${suffix}" 0 failed
  StrCmp $backup "$INSTDIR\.bc-backup${suffix}" 0 failed
!macroend

Section
  !insertmacro Reserve "clean" "" 10
  !insertmacro Reserve "Black Core" "-1" 11
  !insertmacro Reserve "occupied" "-3" 12
  !insertmacro Reserve "occupied" "-4" 13
  !insertmacro Reserve "last" "-63" 14
  SetErrorLevel 15
  ClearErrors
  Call ReserveWorkFolders
  IfErrors 0 failed
  StrCpy $INSTDIR "$EXEDIR\missing"
  SetErrorLevel 16
  ClearErrors
  Call ReserveWorkFolders
  IfErrors 0 failed
  SetErrorLevel 0
failed:
  Quit
SectionEnd
'@ | Set-Content -LiteralPath $runner -Encoding utf8
    & $compiler /V2 /INPUTCHARSET UTF8 $runner
    if ($LASTEXITCODE) { throw "NSIS test compilation failed ($LASTEXITCODE)" }

    foreach ($case in 'clean','Black Core','occupied','last') {
        New-Item -ItemType Directory -Path "$dir\$case" | Out-Null
    }
    # Reproduce an interrupted update with the previous executable still in the backup.
    $markers = @('Black Core\.bc-backup\black-core.exe', 'occupied\.bc-stage\marker',
                 'occupied\.bc-backup\marker', 'occupied\.bc-stage-1\marker')
    foreach ($marker in $markers) {
        [IO.Directory]::CreateDirectory((Split-Path -Parent "$dir\$marker")) | Out-Null
        [IO.File]::WriteAllText("$dir\$marker", $marker)
    }
    # A *file* occupies the third backup name. Only the matching new stage can be removed.
    $markers += 'occupied\.bc-backup-2'
    [IO.File]::WriteAllText("$dir\occupied\.bc-backup-2", 'occupied\.bc-backup-2')
    foreach ($i in 0..62) {
        $suffix = if ($i) { "-$i" } else { '' }
        New-Item -ItemType Directory -Path "$dir\last\.bc-backup$suffix" | Out-Null
    }

    $process = Start-Process -FilePath "$dir\check.exe" -WorkingDirectory $dir -WindowStyle Hidden -PassThru -Wait
    if ($process.ExitCode) { throw "Reservation failed at test $($process.ExitCode)" }
    foreach ($marker in $markers) {
        if ([IO.File]::ReadAllText("$dir\$marker") -cne $marker) { throw "Old data modified in $marker" }
    }
    foreach ($pair in 'clean\', 'Black Core\-1', 'occupied\-3', 'occupied\-4', 'last\-63') {
        $case, $suffix = $pair.Split('\')
        foreach ($kind in 'stage','backup') {
            $folder = "$dir\$case\.bc-$kind$suffix"
            if (!(Test-Path -LiteralPath $folder -PathType Container)) { throw "Missing $folder" }
        }
    }
    foreach ($path in 'Black Core\.bc-stage', 'occupied\.bc-stage-2', 'missing', 'last\.bc-backup-64') {
        if (Test-Path -LiteralPath "$dir\$path") { throw "Unexpected path $path" }
    }
    $entries = @(Get-ChildItem -LiteralPath "$dir\last" -Force)
    if ($entries.Count -ne 65) { throw 'Expected 64 backup folders and one stage.' }
    'PASS. Clean allocation, stale backup, repeated collisions, occupied file, last pair, exhaustion and missing parent.'
} finally {
    # Never remove an existing setup directory or follow a redirected test root.
    $target = Get-Item -LiteralPath $dir -Force
    if ($target.FullName -ne $dir -or $target.Parent.FullName -ne $local.FullName -or
        $target.Name -notmatch '^workfolders-[0-9a-f]{32}$' -or
        ($target.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Unexpected test directory, cleanup skipped.'
    }
    Remove-Item -LiteralPath $target.FullName -Recurse -Force
}

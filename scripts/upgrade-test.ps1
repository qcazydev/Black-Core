#requires -Version 7.0
# Run in a 64-bit PowerShell after building src-tauri\target\release\black-core.exe.
# The optional -Check108Only exercises the harness without claiming a 1.1.0 upgrade.
[CmdletBinding()]
param([switch]$Check108Only)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Use 64-bit PowerShell 7 on Windows.' }

$root = Split-Path -Parent $PSScriptRoot
$local = Join-Path $root '.local'
$compiler = Join-Path $local 'tools\nsis\nsis-3.13\makensis.exe'
$installed = 'C:\Black Core'
$archive = Join-Path $root 'installer\1.0.8\BlackCore-Source.zip'
$release = Join-Path $root 'src-tauri\target\release\black-core.exe'
$uid = [guid]::NewGuid().ToString('N')
$work = Join-Path $local "upgrade-test-$uid"
$dest = Join-Path $work 'Black Core'
$key = "Software\BlackCoreUpgradeTest-$uid"
$reg = "HKCU:\$key"
$links = @((Join-Path $work 'desktop.lnk'),(Join-Path $work 'menu.lnk'))
$utf8 = [Text.UTF8Encoding]::new($true)

function Assert-PlainPath([string]$Path) {
    $dir = [IO.Path]::GetFullPath($Path)
    while ($dir) {
        if ([IO.File]::GetAttributes($dir) -band [IO.FileAttributes]::ReparsePoint) {
            throw "Reparse point not allowed: $dir"
        }
        $dir = [IO.Path]::GetDirectoryName($dir)
    }
}
function Assert-Application([string]$Path,[string]$Version) {
    Assert-PlainPath $Path
    $v = [Diagnostics.FileVersionInfo]::GetVersionInfo($Path)
    if ($v.ProductVersion -ne $Version) { throw "Expected $Version, found $($v.ProductVersion) at $Path" }
}
function New-TestPackage([string]$Version) {
    $old = $Version -eq '1.0.8'
    $stage = Join-Path $work $Version
    $package = Join-Path $stage '.local\package'
    $installer = Join-Path $stage 'installer'
    foreach ($path in $package,$installer,(Join-Path $stage 'src-tauri\icons')) {
        [void][IO.Directory]::CreateDirectory($path)
    }
    # Extract only packaging inputs, never scripts or executables from the source ZIP.
    $source = $root
    if ($old) {
        $source = $stage
        $zip = [IO.Compression.ZipFile]::OpenRead($archive)
        try {
            foreach ($entry in $zip.Entries) {
                if ($entry.FullName -cnotmatch '^(README\.md|installer/(BlackCore\.nsi|WorkFolders\.nsh)|src-tauri/icons/icon\.ico|docs/[a-zA-Z0-9_-]+\.md|docs/screens/[a-zA-Z0-9_-]+\.(png|svg)|runtime/licenses/[a-zA-Z0-9_.-]+\.txt)$') { continue }
                $file = Join-Path $source $entry.FullName
                [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($file))
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry,$file)
            }
        } finally { $zip.Dispose() }
    } else {
        Copy-Item -LiteralPath (Join-Path $root 'installer\WorkFolders.nsh') -Destination $installer
        Copy-Item -LiteralPath (Join-Path $root 'src-tauri\icons\icon.ico') -Destination (Join-Path $stage 'src-tauri\icons')
    }

    $nsi = [IO.File]::ReadAllText((Join-Path $source 'installer\BlackCore.nsi'))
    $nsi = $nsi.Replace('!define REG "Software\Microsoft\Windows\CurrentVersion\Uninstall\BlackCore"',('!define REG "'+$key+'"'))
    $nsi = $nsi.Replace('!define DESKTOP_LINK "$DESKTOP\Black Core.lnk"',('!define DESKTOP_LINK "'+$links[0]+'"'))
    $nsi = $nsi.Replace('!define MENU_LINK "$SMPROGRAMS\Black Core.lnk"',('!define MENU_LINK "'+$links[1]+'"'))
    $nsi = $nsi.Replace('InstallDir "$LOCALAPPDATA\Programs\Black Core"',('InstallDir "'+$dest+'"'))
    $nsi = $nsi.Replace('Local\dev.qcazy.blackcore.setup',"Local\BlackCoreUpgradeTest-$uid")
    $nsi = $nsi.Replace('SetDatablockOptimize on',"SetDatablockOptimize off`nSetCompress off")
    # Neither a manual invocation nor an unexpected /D argument may target another directory.
    $isolate = @'
  SetRegView 64
  IfSilent +2
  Quit
  StrCpy $INSTDIR "__TEST_ROOT__"
'@
    $isolate = $isolate.Replace('__TEST_ROOT__',$dest)
    $nsi = $nsi.Replace('  SetRegView 64',$isolate)
    $nsi = $nsi -replace '(?m)^!define (WVKEY|MUI_FINISHPAGE_RUN\S*)[^\n]*\n',''
    $nsi = $nsi -replace '(?ms)^Function WebViewPresent\r?\n.*?^Function EnsureWebView\r?\n.*?^FunctionEnd\r?\n',''
    $nsi = $nsi.Replace('  Call EnsureWebView','')
    $template = $nsi + [IO.File]::ReadAllText((Join-Path $installer 'WorkFolders.nsh'))
    if (!$nsi.Contains($isolate) -or !$nsi.Contains($key) -or !$nsi.Contains($links[0]) -or !$nsi.Contains($links[1]) -or
        !$nsi.Contains('SetCompress off') -or !$nsi.Contains("Local\BlackCoreUpgradeTest-$uid") -or
        $template -match 'HKLM|EdgeUpdate|WebViewPresent|EnsureWebView|WebView2-x64|dev\.qcazy|\$(DESKTOP|SMPROGRAMS|LOCALAPPDATA|APPDATA)|CurrentVersion\\Uninstall|(?m)^\s*Exec') {
        throw 'Test isolation failed. Check the installer template before updating this script.'
    }
    $script = Join-Path $installer 'BlackCore.nsi'
    [IO.File]::WriteAllText($script,$nsi,$utf8)

    # Same inventory format as scripts/package.ps1, with absolute read-only inputs.
    $files = [ordered]@{}
    $files['black-core.exe'] = if ($old) { Join-Path $installed 'black-core.exe' } else { $release }
    $files['icon.ico'] = Join-Path $stage 'src-tauri\icons\icon.ico'
    $files['README.md'] = Join-Path $source 'README.md'
    if (!$old) { $files['CHANGELOG.md'] = Join-Path $source 'CHANGELOG.md' }
    foreach ($name in 'mark.svg','native-chat.png','native-library.png','native-import.png','native-comparison.png','native-installed.png') {
        $files["docs\screens\$name"] = Join-Path $source "docs\screens\$name"
    }
    foreach ($item in (Get-ChildItem -LiteralPath (Join-Path $source 'docs') -File -Filter '*.md')) {
        $files["docs\$($item.Name)"] = $item.FullName
    }
    foreach ($item in (Get-ChildItem -LiteralPath (Join-Path $source 'runtime\licenses') -File)) {
        $files["runtime\licenses\$($item.Name)"] = $item.FullName
    }
    # Do not enumerate the installed directory. Read only the fixed 1.0.8 runtime files.
    foreach ($backend in 'cpu','cuda') {
        if ($old) {
            $libraries = @(
                'ggml-base.dll','ggml.dll','libomp.dll','LICENSE-LLVM-OpenMP','llama-common.dll',
                'llama-server-impl.dll','llama-server.exe','llama.dll','msvcp140.dll','mtmd.dll',
                'vcruntime140_1.dll','vcruntime140.dll'
            )
            foreach ($cpu in 'alderlake','cannonlake','cascadelake','cooperlake','haswell','icelake','ivybridge','piledriver','sandybridge','sapphirerapids','skylakex','sse42','x64','zen4') {
                $libraries += "ggml-cpu-$cpu.dll"
            }
            if ($backend -eq 'cuda') { $libraries += 'cublas64_13.dll','cublasLt64_13.dll','cudart64_13.dll','ggml-cuda.dll' }
            foreach ($lib in $libraries) {
                $relative = "runtime\$backend\$lib"
                $files[$relative] = Join-Path $installed $relative
            }
        } else {
            foreach ($item in (Get-ChildItem -LiteralPath (Join-Path $root "runtime\$backend") -File -Recurse -Force)) {
                $files[[IO.Path]::GetRelativePath($root,$item.FullName)] = $item.FullName
            }
        }
    }
    foreach ($lib in 'msvcp140.dll','vcruntime140.dll','vcruntime140_1.dll') { $files[$lib] = $files["runtime\cpu\$lib"] }

    $folders = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    $handles = @{}
    $digests = @{}
    $lines = [Collections.Generic.List[string]]::new()
    $lines.Add('!define BC_VERSION "'+$Version+'"')
    $lines.Add('!macro Payload action')
    $total = [long]0
    try {
        foreach ($target in $files.Keys) {
            $inputPath = $files[$target]
            if ($target -match '["$*:<>?|!\r\n]|(^|\\)\.{1,2}(\\|$)' -or [IO.Path]::IsPathRooted($target) -or $inputPath -match '["$!\r\n]') {
                throw "Unsupported installer path: $target"
            }
            Assert-PlainPath $inputPath
            if (!$handles.ContainsKey($inputPath)) {
                $handles[$inputPath] = [IO.File]::Open($inputPath,'Open','Read','Read')
            }
            $length = $handles[$inputPath].Length
            if ($length -le 0) { throw "Empty package asset: $inputPath" }
            $total += $length
            $digests[$target] = (Get-FileHash -LiteralPath $inputPath -Algorithm SHA256).Hash
            $parent = [IO.Path]::GetDirectoryName($target)
            $folder = $parent
            while ($folder) {
                [void]$folders.Add($folder)
                $folder = [IO.Path]::GetDirectoryName($folder)
            }
            if ($parent) { $parent = '\' + $parent }
            $line = '"{0}" "{1}" "{2}" "{3}" {4}' -f $inputPath,$target,$parent,[IO.Path]::GetFileName($target),$length
            $lines.Add('  !insertmacro ${action} '+$line)
        }
        $lines.Add('!macroend')
        $lines.Add('!macro Managed action')
        $lines.Add('  !insertmacro Payload ${action}')
        $lines.Add('  !insertmacro ${action} "" "Uninstall.exe" "" "Uninstall.exe" 0')
        $lines.Add('!macroend')
        $lines.Add('!macro Directories action')
        foreach ($folder in ($folders | Sort-Object Length, {$_})) {
            $lines.Add('  !insertmacro ${action} "'+$folder+'"')
        }
        $lines.Add('!macroend')
        $lines.Add('!macro RemoveEmptyDirectories base')
        foreach ($folder in ($folders | Sort-Object Length, {$_} -Descending)) {
            $lines.Add('  RMDir "${base}\'+$folder+'"')
        }
        $lines.Add('!macroend')
        $lines.Add('!define BC_SIZE_KB '+[Math]::Ceiling($total/1024))
        [IO.File]::WriteAllLines((Join-Path $package 'manifest.nsh'),$lines,$utf8)
        Write-Host "Compiling $Version with $($files.Count) managed files..."
        & $compiler /V2 /INPUTCHARSET UTF8 $script | Out-Host
        if ($LASTEXITCODE) { throw "NSIS compilation failed ($LASTEXITCODE)." }
    } finally {
        foreach ($handle in $handles.Values) { $handle.Dispose() }
    }
    return @{ setup = Join-Path $package 'BlackCore-Setup-x64.exe'; digests = $digests; version = $Version }
}

function Invoke-IsolatedSetup([string]$Path,[int]$Expected=0) {
    Assert-PlainPath $Path
    if (![IO.Path]::GetFullPath($Path).StartsWith("$work\",[StringComparison]::OrdinalIgnoreCase)) { throw "Unexpected test executable: $Path" }
    $process = Start-Process -FilePath $Path -ArgumentList '/S' -WorkingDirectory $work -PassThru -Wait -WindowStyle Hidden
    if ($process.ExitCode -ne $Expected) {
        throw "$Path exited with $($process.ExitCode), expected $Expected"
    }
}

function Assert-InstalledPackage($Package) {
    $record = Get-ItemProperty -LiteralPath $reg
    if ($record.InstallLocation -ne $dest -or $record.DisplayVersion -ne $Package.version) {
        throw "Unexpected test registry values for $($Package.version)"
    }
    foreach ($link in $links) {
        if (!(Test-Path -LiteralPath $link -PathType Leaf)) { throw "Missing isolated shortcut: $link" }
    }
    Assert-Application (Join-Path $dest 'black-core.exe') $Package.version
    foreach ($name in $Package.digests.Keys) {
        if ((Get-FileHash -LiteralPath (Join-Path $dest $name) -Algorithm SHA256).Hash -ne $Package.digests[$name]) {
            throw "Unexpected installed bytes for $name"
        }
    }
    Write-Host "Verified registry, shortcuts and $($Package.digests.Count) SHA-256 digests for $($Package.version)."
}

function New-UserFixture {
    $sample = @{}
    # Force ReserveWorkFolders to leave two separate pre-existing recovery directories intact.
    foreach ($name in '.bc-stage\old.txt','.bc-backup-1\old.txt','models\sample.gguf','project\main.py','runtime\cpu\user.txt','user note.txt') {
        $path = Join-Path $dest $name
        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
        [IO.File]::WriteAllText($path,"Data $name $uid")
        $sample[$path] = (Get-FileHash -LiteralPath $path).Hash
    }
    $db = Join-Path $dest 'profile\black-core.sqlite3'
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($db))
    $seed = @'
const { DatabaseSync } = require("node:sqlite");
const [dbPath, root] = process.argv.slice(2);
const db = new DatabaseSync(dbPath);
db.exec("CREATE TABLE docs (kind TEXT NOT NULL, id TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY(kind,id)); CREATE TABLE roots(path TEXT PRIMARY KEY NOT NULL); CREATE TABLE samples(at INTEGER PRIMARY KEY, value TEXT NOT NULL); PRAGMA user_version=1;");
const save = db.prepare("INSERT INTO docs VALUES(?,?,?)");
save.run("project","p",JSON.stringify({id:"p",name:"Test",root,instructions:"Keep"}));
save.run("chat","c",JSON.stringify({id:"c",project:"p",title:"Test",at:1,messages:[{id:"q",role:"user",at:1,content:"Hello"}]}));
save.run("settings","main",JSON.stringify({provider:"builtin",size:15,offline:true}));
db.prepare("INSERT INTO roots VALUES(?)").run(root);
db.close();
'@
    $seed | & node --no-warnings - $db (Join-Path $dest 'project')
    if ($LASTEXITCODE) { throw 'Creating the synthetic SQLite database requires Node.js with node:sqlite.' }
    $sample[$db] = (Get-FileHash -LiteralPath $db).Hash
    return $sample
}

function Assert-UserFixture($Sample) {
    foreach ($file in $Sample.Keys) {
        if ((Get-FileHash -LiteralPath $file).Hash -ne $Sample[$file]) { throw "Changed user fixture: $file" }
    }
    foreach ($folder in '.bc-backup','.bc-stage-1','.bc-stage-2','.bc-backup-2') {
        if (Test-Path -LiteralPath (Join-Path $dest $folder)) { throw "Unexpected leftover directory: $folder" }
    }
}

Assert-PlainPath $local
Assert-PlainPath $compiler
Assert-PlainPath $archive
Assert-Application (Join-Path $installed 'black-core.exe') '1.0.8'
if (!$Check108Only) {
    Assert-Application $release '1.1.0'
    $config = Get-Content -LiteralPath (Join-Path $root 'src-tauri\tauri.conf.json') -Raw | ConvertFrom-Json
    if ($config.version -ne '1.1.0') { throw 'Expected Black Core 1.1.0 source files.' }
}
if ($work -match '["$!\r\n]' -or (Test-Path -LiteralPath $work) -or (Test-Path -LiteralPath $reg)) { throw 'Invalid fixture or test registry key.' }
[void](New-Item -ItemType Directory -Path $work)
try {
    $oldPackage = New-TestPackage '1.0.8'
    $upgrade = if ($Check108Only) { $oldPackage } else { New-TestPackage '1.1.0' }
    Invoke-IsolatedSetup $oldPackage.setup
    Assert-InstalledPackage $oldPackage
    $sample = New-UserFixture

    $lock = [IO.File]::Open((Join-Path $dest 'black-core.exe'),'Open','Read','None')
    try { Invoke-IsolatedSetup $upgrade.setup 6 } finally { $lock.Dispose() }
    Assert-InstalledPackage $oldPackage
    Assert-UserFixture $sample
    Write-Host 'Locked application returned code 6 without replacing the old version.'

    Invoke-IsolatedSetup $upgrade.setup
    Assert-InstalledPackage $upgrade
    Assert-UserFixture $sample
    $uninstall = Join-Path $dest 'Uninstall.exe'
    Invoke-IsolatedSetup $uninstall
    Assert-UserFixture $sample
    foreach ($path in @($reg,$uninstall) + $links) {
        if (Test-Path -LiteralPath $path) { throw "Uninstall did not remove: $path" }
    }
    foreach ($name in $upgrade.digests.Keys) {
        if (Test-Path -LiteralPath (Join-Path $dest $name)) { throw "Uninstall left a managed file: $name" }
    }
    if ($Check108Only) {
        Write-Host 'PASS: isolated 1.0.8 install, reinstall, lock, uninstall and synthetic data checks. No upgrade tested.'
    } else {
        Write-Host 'PASS: isolated 1.0.8 -> 1.1.0 upgrade, lock, uninstall and synthetic SQLite/file preservation.'
    }
} finally {
    # Never clean another test run or a redirected directory.
    if ($key -ceq "Software\BlackCoreUpgradeTest-$uid" -and $uid -cmatch '^[0-9a-f]{32}$') {
        [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKey($key,$false)
    }
    $resolved = (Resolve-Path -LiteralPath $work).Path
    Assert-PlainPath $resolved
    if ([IO.Path]::GetDirectoryName($resolved) -ne $local -or [IO.Path]::GetFileName($resolved) -cne "upgrade-test-$uid" -or $uid -cnotmatch '^[0-9a-f]{32}$') {
        throw 'Refusing to remove a path outside the test workspace.'
    }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}

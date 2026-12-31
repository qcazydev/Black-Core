# Windows 11 acceptance test. Only use on a machine without an installed copy.
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
Set-Location $root
$setup="$root\installer\BlackCore-Setup-x64.exe"
$dest="$root\.local\qa-install"
$reg="HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\BlackCore"
$links=@("$([Environment]::GetFolderPath('Desktop'))\Black Core.lnk","$([Environment]::GetFolderPath('Programs'))\Black Core.lnk")
$profile="$env:LOCALAPPDATA\dev.qcazy.blackcore"
$db="$profile\black-core.sqlite3"
$marker="$dest\test-user-file.txt"
if (!(Test-Path -LiteralPath $setup -PathType Leaf)) { throw "Build the setup first" }
foreach ($path in @($reg,$dest)+$links) {
    if(Test-Path -LiteralPath $path){throw "Existing copy or shortcut, cannot test here: $path"}
}
if(Test-Path -LiteralPath $profile){throw 'Use a fresh Windows profile to avoid accessing user data.'}
function Invoke-BlackCoreSetup([int]$Expected) {
    $p=Start-Process -FilePath $setup -ArgumentList "/S /D=$dest" -Wait -WindowStyle Hidden -PassThru
    Write-Output "Installer returned $($p.ExitCode), expected $Expected"
    if($p.ExitCode -ne $Expected){throw 'Unexpected setup result'}
}
function Assert-BlackCoreLocation {
    if((Get-ItemPropertyValue -LiteralPath $reg -Name InstallLocation) -ne $dest){throw "Wrong install location"}
    $shell=New-Object -ComObject WScript.Shell
    foreach($link in $links) {
        if(!(Test-Path -LiteralPath $link) -or $shell.CreateShortcut($link).TargetPath -ne "$dest\black-core.exe"){throw "Wrong shortcut: $link"}
    }
    foreach($rel in 'black-core.exe','runtime\cpu\llama-server.exe','runtime\cuda\llama-server.exe','runtime\cuda\cublasLt64_13.dll','runtime\licenses\llama.cpp-MIT.txt') {
        $origin=if($rel -eq 'black-core.exe'){"$root\src-tauri\target\release\$rel"}else{"$root\$rel"}
        if((Get-FileHash -LiteralPath "$dest\$rel").Hash -ne (Get-FileHash -LiteralPath $origin).Hash){throw "Wrong content $rel"}
    }
    'PASS. Registered path, two shortcuts and five payload hashes.'
}
Invoke-BlackCoreSetup 0
Assert-BlackCoreLocation
$tag=[guid]::NewGuid().ToString()
Set-Content -LiteralPath $marker -Value $tag -NoNewline
node tests/installed.mjs
if($LASTEXITCODE){throw 'Release smoke test failed'}
$before=(Get-FileHash -LiteralPath $db).Hash
$lock=[IO.File]::Open("$dest\black-core.exe",'Open','Read','None')
try{Invoke-BlackCoreSetup 6}finally{$lock.Dispose()}
Invoke-BlackCoreSetup 0
Assert-BlackCoreLocation
function Assert-BlackCoreData {
    if((Get-FileHash -LiteralPath $db).Hash -ne $before){throw 'Database modified'}
    if((Get-Content -LiteralPath $marker -Raw) -ne $tag){throw 'Unmanaged file modified'}
}
Assert-BlackCoreData
'PASS. Upgrade preserved SQLite and unmanaged file.'
$uninstaller=Start-Process -FilePath "$dest\Uninstall.exe" -ArgumentList '/S' -Wait -PassThru -WindowStyle Hidden
if($uninstaller.ExitCode){throw 'Uninstaller failed'}
for($i=0; $i -lt 100 -and (Test-Path -LiteralPath $reg); $i++){Start-Sleep -Milliseconds 200}
foreach($path in @($reg,"$dest\black-core.exe","$dest\Uninstall.exe","$dest\runtime")+$links){
    if(Test-Path -LiteralPath $path){throw "Leftover: $path"}
}
Assert-BlackCoreData
'PASS. Removed installed files and shortcuts, preserved data and unmanaged file.'


# Explicit source inventory. SDK archives, keys, profiles, models and build outputs
# never belong in the source distribution.
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
Set-Location $root
$files=@('.gitignore','.gitattributes','index.html','package.json','pnpm-lock.yaml','README.md','CHANGELOG.md','tsconfig.json',
    'src-tauri/build.rs','src-tauri/Cargo.toml','src-tauri/Cargo.lock','src-tauri/tauri.conf.json',
    'installer/BlackCore.nsi','installer/WorkFolders.nsh')
$folders=@('docs','public','src','src-tauri/capabilities','src-tauri/icons','src-tauri/src','scripts','tests','runtime/licenses')
$dst=Join-Path $root 'installer\BlackCore-Source.zip'
$archivePath=Join-Path $root '.local\package\source.zip'
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $archivePath) | Out-Null
if(Test-Path 'installer/QA.md'){$files+='installer/QA.md'}
foreach($folder in $folders){
    $files+=Get-ChildItem -LiteralPath $folder -Recurse -File | ForEach-Object {
        if($_.Attributes -band [IO.FileAttributes]::ReparsePoint){throw "Unexpected link $_"}
        [IO.Path]::GetRelativePath($root,$_.FullName).Replace('\','/')
    }
}
$stream=[IO.File]::Open($archivePath, [IO.FileMode]::Create)
$zip=[IO.Compression.ZipArchive]::new($stream,[IO.Compression.ZipArchiveMode]::Create)
try {
    foreach($name in $files){
        if($name -match '\.(dll|exe|part|gguf|sqlite3|env|log|key|pem)$|(^|/)\.\.(/|$)'){throw "Unexpected content $name"}
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,(Join-Path $root $name),$name)
    }
}finally{$zip.Dispose();$stream.Dispose()}
$archive=[IO.Compression.ZipFile]::OpenRead($archivePath)
try{
    if($archive.Entries.Count -ne $files.Count){throw 'Source file count mismatch'}
    foreach($name in $files){
        $entry=$archive.GetEntry($name)
        $reader=$entry.Open()
        try{
            if((Get-FileHash -InputStream $reader).Hash -ne (Get-FileHash -LiteralPath $name).Hash){throw "Source file mismatch $name"}
        }finally{$reader.Dispose()}
    }
    "Verified $($files.Count) source files"
}finally{$archive.Dispose()}
[IO.File]::Move($archivePath,$dst,$true)
$hashes=foreach($name in 'BlackCore-Setup-x64.exe','BlackCore-Source.zip'){
    $digest=(Get-FileHash -LiteralPath (Join-Path $root "installer\$name")).Hash
    "$digest  $name"
}
[IO.File]::WriteAllText((Join-Path $root 'installer/SHA256SUMS.txt'), ($hashes -join "`n") + "`n", [Text.Encoding]::ASCII)
$hashes


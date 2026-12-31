#requires -Version 7.0
<#
    .\scripts\publish-release.ps1              Проверка файлов без сети
    .\scripts\publish-release.ps1 -Publish     Создать или продолжить черновик и опубликовать
    Используется авторизация официального gh для github.com. Сначала отправьте
    исходники в основную ветку. После обрыва повторите ту же команду с теми же
    файлами. GitHub принимает отдельный файл целиком, докачки по байтам нет.
#>
[CmdletBinding()]
param(
    [switch]$Publish,
    [ValidateRange(1,10)][int]$Attempts = 4
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
Set-StrictMode -Version Latest
$root = Split-Path -Parent $PSScriptRoot
$repo = 'qcazydev/Black-Core'
$conf = Join-Path $root 'src-tauri/tauri.conf.json'
$version = (Get-Content -LiteralPath $conf -Raw -Encoding UTF8 | ConvertFrom-Json).version
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Проверьте версию в tauri.conf.json.' }
$tag = "v$version"
$title = "Black Core $version"
$notesPath = Join-Path $root 'docs/RELEASE.md'
$notes = (Get-Content -LiteralPath $notesPath -Raw -Encoding UTF8).Replace("`r`n","`n").Trim()
if (!$notes) { throw 'Заполните docs/RELEASE.md.' }

# Перечень файлов фиксирован. SHA256SUMS.txt не управляет путями для отправки.
$installer = Join-Path $root 'installer'
if ((Get-Item -LiteralPath $installer).Attributes -band [IO.FileAttributes]::ReparsePoint) {
    throw 'Каталог installer не должен быть ссылкой.'
}
$files = [ordered]@{}
foreach ($name in 'BlackCore-Source.zip','SHA256SUMS.txt','BlackCore-Setup-x64.exe') {
    $file = Get-Item -LiteralPath (Join-Path $installer $name)
    if ($file.PSIsContainer -or $file.Length -le 0 -or $file.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "Недопустимый файл $name"
    }
    $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
    $files[$name] = @{ Path=$file.FullName; Size=$file.Length; Digest="sha256:$hash" }
    Write-Host "$hash  $name"
}
$lines = @(Get-Content -LiteralPath $files['SHA256SUMS.txt'].Path -Encoding ASCII)
if ($lines.Count -ne 2) { throw 'Неожиданное число строк в SHA256SUMS.txt.' }
foreach ($name in 'BlackCore-Setup-x64.exe','BlackCore-Source.zip') {
    $hash = $files[$name].Digest.Substring(7)
    if ($lines -notcontains "$hash  $name") { throw "Не совпала контрольная сумма $name" }
}
if ([Diagnostics.FileVersionInfo]::GetVersionInfo($files['BlackCore-Setup-x64.exe'].Path).ProductVersion -cne $version) {
    throw 'Версия установщика отличается от tauri.conf.json.'
}
$archive = [IO.Compression.ZipFile]::OpenRead($files['BlackCore-Source.zip'].Path)
try {
    $reader = [IO.StreamReader]::new($archive.GetEntry('src-tauri/tauri.conf.json').Open())
    try { $zipVersion = ($reader.ReadToEnd() | ConvertFrom-Json).version } finally { $reader.Dispose() }
    if ($zipVersion -cne $version) { throw 'Проверьте версию в архиве исходников.' }
} finally { $archive.Dispose() }

if (!$Publish) {
    Write-Output "Проверка $repo $tag завершена. Для публикации укажите -Publish."
    return
}

$gh = (Get-Command gh.exe -CommandType Application -ErrorAction Stop).Source
$destination = "github.com/$repo"
$api = "repos/$repo"
function Read-GitHubJson([string]$Path, [switch]$Pages) {
    $parameters = @('api','--hostname','github.com',$Path)
    if ($Pages) { $parameters += '--paginate','--slurp' }
    for ($i=1; $i -le $Attempts; $i++) {
        $json = & $gh @parameters 2>$null
        if (!$LASTEXITCODE) { return ($json -join "`n" | ConvertFrom-Json -NoEnumerate) }
        if ($i -lt $Attempts) { Start-Sleep -Seconds ([Math]::Min(60,5*$i)) }
    }
    throw "Не удалось получить $Path. Проверьте соединение и gh auth status для github.com."
}
function Find-BlackCoreRelease {
    # Список включает доступные текущему пользователю черновики.
    $pages = Read-GitHubJson "$api/releases?per_page=100" -Pages
    $found = @(foreach ($page in $pages) {
        foreach ($item in $page) { if ($item.tag_name -ceq $tag) { $item } }
    })
    if ($found.Count -gt 1) { throw "Найдено несколько выпусков $tag. Проверьте черновики." }
    if ($found.Count) { return $found[0] }
}
function Get-VerifiedAssets($Release) {
    if ($Release.tag_name -cne $tag -or $Release.prerelease -or $Release.name -cne $title -or
        ([string]$Release.body).Replace("`r`n","`n").Trim() -cne $notes) {
        throw "Описание, название или тип выпуска $tag отличается. Автоматическая замена отключена."
    }
    if ($Release.draft -and $Release.author.id -ne $author) {
        throw 'Черновик принадлежит другому пользователю. Публикация отменена.'
    }
    $verified = @{}
    foreach ($asset in $Release.assets) {
        $key = $asset.name
        if ($key -cnotin $files.Keys -or $verified.ContainsKey($key)) {
            throw "В выпуске есть посторонний или повторный файл $key. Публикация отменена."
        }
        if ($asset.state -ne 'uploaded' -or !$asset.PSObject.Properties['digest'] -or !$asset.digest) {
            throw "Загрузка $key не завершена или SHA-256 ещё недоступен. Проверьте черновик и повторите запуск. Файлы не удаляются."
        }
        if ($asset.size -ne $files[$key].Size -or $asset.digest -ne $files[$key].Digest) {
            throw "Размер или SHA-256 файла $key на GitHub отличается. Замена отключена."
        }
        $verified[$key] = $true
    }
    if (!$Release.draft -and $verified.Count -ne $files.Count) {
        throw "Выпуск $tag уже опубликован с другим набором файлов."
    }
    return $verified
}

$author = (Read-GitHubJson 'user').id
$release = Find-BlackCoreRelease
if (!$release) {
    $branch = (Read-GitHubJson $api).default_branch
    $target = (Read-GitHubJson "$api/commits/$branch").sha
    if ($target -notmatch '^[a-f0-9]{40}$') { throw 'Не удалось определить целевой коммит.' }
    & $gh release create $tag --repo $destination --draft --target $target --title $title --notes-file $notesPath
    # Даже если ответ потерялся, не создаём второй черновик.
    $release = Find-BlackCoreRelease
    if (!$release) { throw "Создание черновика $tag не подтверждено." }
}
$id = $release.id
$verified = Get-VerifiedAssets $release
foreach ($name in $files.Keys) {
    if ($verified.ContainsKey($name)) { Write-Host "Уже проверен $name"; continue }
    for ($i=1; $i -le $Attempts; $i++) {
        if (!$release.draft) { throw 'Публикация уже выполнена. Загрузка отменена.' }
        Write-Host "Загрузка $name, попытка $i из $Attempts"
        & $gh release upload $tag $files[$name].Path --repo $destination
        if ($LASTEXITCODE) { Start-Sleep -Seconds ([Math]::Min(120,10*$i)) }
        # Проверяем результат и после ошибки сети, когда файл мог дойти целиком.
        $release = Read-GitHubJson "$api/releases/$id"
        $verified = Get-VerifiedAssets $release
        if ($verified.ContainsKey($name)) { break }
    }
    if (!$verified.ContainsKey($name)) { throw "Не удалось загрузить $name. Черновик сохранён." }
}
$release = Find-BlackCoreRelease
if (!$release -or $release.id -ne $id -or (Get-VerifiedAssets $release).Count -ne $files.Count) {
    throw 'Черновик изменился или неполон. Публикация отменена.'
}
if ($release.draft) {
    & $gh release edit $tag --repo $destination --draft=false
    $release = Read-GitHubJson "$api/releases/$id"
    if ($release.draft -or (Get-VerifiedAssets $release).Count -ne $files.Count) {
        throw "Публикация $tag не подтверждена. Проверьте статус перед повторным запуском."
    }
}
Write-Output "Опубликован и проверен $($release.html_url)"

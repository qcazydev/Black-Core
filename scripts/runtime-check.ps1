# Standalone hardware check for the packaged server. For the Black Core adapter
# itself use the ignored Rust integration test in docs/ENGINE.md.
param(
    [ValidateSet('cpu','cuda')] [string]$Backend = 'cpu',
    [ValidateSet('0.6B','1.7B')] [string]$Size = '0.6B',
    [ValidateRange(1,29)] [int]$Layers = 16
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$name = "Qwen3-$Size-Q8_0"
$weights = (Resolve-Path -LiteralPath (Join-Path $root ".local\models\$name.gguf")).Path
$dir = Join-Path $root "runtime\$Backend"
$info = [Diagnostics.ProcessStartInfo]::new((Join-Path $dir 'llama-server.exe'))
$info.WorkingDirectory = $dir
$info.UseShellExecute = $false
$info.CreateNoWindow = $true
$info.RedirectStandardError = $true
$info.RedirectStandardOutput = $true
$info.Environment.Clear()
foreach ($key in 'SystemRoot','WINDIR','TEMP','TMP','LOCALAPPDATA','APPDATA','USERPROFILE','PROGRAMDATA','ProgramFiles','ProgramFiles(x86)','NUMBER_OF_PROCESSORS') {
    $info.Environment[$key] = [Environment]::GetEnvironmentVariable($key)
}
$info.Environment['PATH'] = Join-Path $env:SystemRoot 'System32'
$token = [Guid]::NewGuid().ToString('N')
$info.Environment['LLAMA_API_KEY'] = $token
$probe = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,0)
$probe.Start()
$port = $probe.LocalEndpoint.Port
$probe.Stop()
$base = "http://127.0.0.1:$port"
$settings = @('--host','127.0.0.1','--port',"$port",'--offline','--no-ui','--no-agent','--no-slots','--no-mmproj','--cache-ram','0','--log-colors','off','--parallel','1','--ctx-size','2048','--alias',$name,'--model',$weights,'--threads','6')
if ($Backend -eq 'cpu') { $settings += '--device','none','--fit','off' }
else { $settings += '--device','CUDA0','--fit','on','--fit-target','1024','--gpu-layers',"$Layers",'--verbosity','4' }
foreach ($value in $settings) { $info.ArgumentList.Add($value) }
$handler = [Net.Http.SocketsHttpHandler]::new()
$handler.MaxResponseDrainSize = 0
$handler.UseProxy = $false
$handler.AllowAutoRedirect = $false
$client = [Net.Http.HttpClient]::new($handler)
$client.Timeout = [TimeSpan]::FromSeconds(60)
$timer = [Diagnostics.Stopwatch]::StartNew()
$process = [Diagnostics.Process]::Start($info)
$logs = $process.StandardError.ReadToEndAsync()
$outText = $process.StandardOutput.ReadToEndAsync()
try {
    do {
        Start-Sleep -Milliseconds 150
        if ($process.HasExited) { throw "llama.cpp exited: $($process.ExitCode)" }
        if ($timer.Elapsed.TotalSeconds -gt 180) { throw 'Startup timed out' }
        $ready = $false
        try { $health = $client.GetAsync("$base/health").GetAwaiter().GetResult(); $ready = $health.IsSuccessStatusCode; $health.Dispose() } catch {}
    } until ($ready)
    $unauth = $client.PostAsync("$base/v1/chat/completions",[Net.Http.StringContent]::new('{}',[Text.Encoding]::UTF8,'application/json')).GetAwaiter().GetResult()
    if ([int]$unauth.StatusCode -ne 401) { throw "Unexpected unauthenticated status: $($unauth.StatusCode)" }
    $unauth.Dispose()
    $client.DefaultRequestHeaders.Authorization = [Net.Http.Headers.AuthenticationHeaderValue]::new('Bearer',$token)
    $models = $client.GetStringAsync("$base/v1/models").GetAwaiter().GetResult() | ConvertFrom-Json
    if ($models.data[0].id -ne $name) { throw 'Model discovery mismatch' }
    Write-Output "Ready $Backend $name in $($timer.ElapsedMilliseconds) ms. Missing token denied (401)."
    foreach ($mode in 'full','cancel','resume') {
        $prompt = if ($mode -eq 'cancel') {'List 100 cities. /no_think'} else {'Reply with one word HELLO. /no_think'}
        $payload = @{model=$name; stream=$true; stream_options=@{include_usage=$true}; temperature=0; max_tokens=128; messages=@(@{role='user';content=$prompt})} | ConvertTo-Json -Depth 6
        $req = [Net.Http.HttpRequestMessage]::new([Net.Http.HttpMethod]::Post,"$base/v1/chat/completions")
        $req.Content = [Net.Http.StringContent]::new($payload,[Text.Encoding]::UTF8,'application/json')
        $timer.Restart()
        $res = $client.SendAsync($req,[Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
        [void]$res.EnsureSuccessStatusCode()
        $reader = [IO.StreamReader]::new($res.Content.ReadAsStream())
        $first = $null
        $usage = $null
        $timings = $null
        $text = ''
        try {
            while (($line=$reader.ReadLineAsync().WaitAsync([TimeSpan]::FromSeconds(60)).GetAwaiter().GetResult()) -ne $null) {
                if ($line -eq 'data: [DONE]') { break }
                if (!$line.StartsWith('data:')) {continue}
                $event = $line.Substring(5) | ConvertFrom-Json
                if ($event.usage) { $usage = $event.usage }
                if ($event.timings) { $timings = $event.timings }
                if ($event.choices.Count -gt 0 -and $event.choices[0].delta.content) {
                    if ($null -eq $first) { $first = $timer.ElapsedMilliseconds }
                    $text += $event.choices[0].delta.content
                    if ($mode -eq 'cancel') { break }
                }
            }
        } finally { $reader.Dispose(); $res.Dispose(); $req.Dispose() }
        if (!$text) { throw "No streamed text, $mode" }
        if ($mode -ne 'cancel' -and !$usage.completion_tokens) {throw 'No completion token count'}
        [pscustomobject]@{mode=$mode; firstTextMs=$first; durationMs=$timer.ElapsedMilliseconds; text=$text; usage=$usage; timings=$timings} | ConvertTo-Json -Compress -Depth 5
    }
} finally {
    $client.Dispose()
    if (!$process.HasExited) { $process.Kill($true) }
    $process.WaitForExit()
    $log = $logs.GetAwaiter().GetResult().Replace($token,'***')
    $outText.GetAwaiter().GetResult().Replace($token,'***') -split '[\r\n]+' | Where-Object { $_ -match '(offloaded |CUDA0|RTX 5060|warning|error|failed|cancel)' } | Select-Object -Last 16
    $process.Dispose()
    $log -split '[\r\n]+' | Where-Object { $_ -match '(offloaded |CUDA0|RTX 5060|warning|error|failed|cancel)' } | Select-Object -Last 16
    $socket=[Net.Sockets.TcpClient]::new()
    try { $socket.Connect('127.0.0.1',$port) } catch [Net.Sockets.SocketException] {}
    if ($socket.Connected) { $socket.Dispose(); throw 'Server port still open' }
    $socket.Dispose()
    Write-Output 'Server exited and port closed.'
}
if ($Backend -eq 'cuda' -and $log -notmatch 'offloaded [1-9][0-9]*/[0-9]+ layers to GPU') { throw 'No GPU layers reported' }

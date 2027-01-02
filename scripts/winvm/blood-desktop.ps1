# Run from an isolated test cut with a copied board and matching project.
param([Parameter(Mandatory)][string]$Board, [ValidateSet('pcb','sch','studio')][string]$Document = 'pcb')
$ErrorActionPreference = 'Stop'
# Require discovery from the cut, without a test or developer runtime override.
foreach ($key in 'BACKPLANE_PREFIX','BACKPLANE_BUILDS','BACKPLANE_KICAD_BLOOD','BACKPLANE_KICAD_CLI','BACKPLANE_KICAD_ENGINE','KICAD_CLI','KICAD_BLOOD_LIB','KICAD_API_DESCRIPTOR','BLOOD_KICAD_BRIDGE','BACKPLANE_STEP2GLB') {
    Remove-Item "Env:$key" -ErrorAction SilentlyContinue
}
$root = (Resolve-Path -LiteralPath (Split-Path -Parent $Board)).Path
$project = [IO.Path]::ChangeExtension((Resolve-Path -LiteralPath $Board).Path, 'kicad_pro')
if (!(Test-Path -LiteralPath $project)) { throw 'Project missing' }
$dir = Join-Path $PSScriptRoot "test-$PID"
$env:APPDATA = "$dir\Roaming"
$env:LOCALAPPDATA = "$dir\Local"
$env:BACKPLANE_AGENTS = "$dir\agents"
$env:BACKPLANE_HOME = "$dir\hub"
$env:BACKPLANE_GPUI_ASSETS = "$PSScriptRoot\assets"
$env:BACKPLANE_NO_UPDATE = '1'
$env:BACKPLANE_GPUI_HOLD = '1'
# The UI VM uses software DirectX. Use an HWND swap chain and bound the raster work.
$env:GPUI_DISABLE_DIRECT_COMPOSITION = '1'
$env:BACKPLANE_GPUI_SIZE = '1000x700'
$port = Get-Random -Minimum 18000 -Maximum 32000
New-Item -ItemType Directory -Path $env:BACKPLANE_AGENTS,$env:BACKPLANE_HOME | Out-Null
$cwd = (New-Item -ItemType Directory -Path "$dir\empty").FullName
$now = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
$events = @(
    (@{'$'='ProjectCreated';id='p1';title='PCB';root=$root;at=$now} | ConvertTo-Json -Compress)
    (@{'$'='ThreadCreated';id='t1';project='p1';title='Embedded KiCad';env='local';branch='';worktree='';provider='claude';model='';at=$now} | ConvertTo-Json -Compress)
)
[IO.File]::WriteAllLines("$dir\hub\events.jsonl", [string[]]$events)
$rail = if ($Document -eq 'pcb') { 'Board' } else { 'Schematic' }
'[{"select":0},{"wait":2000},{"click":"rail:Board","within":20000},{"wait":2500},{"click":"ui:Edit","within":30000},{"wait":350000}]'.Replace('rail:Board', "rail:$rail") | Set-Content -Encoding Ascii "$dir\script.json"
if ($Document -eq 'studio') {
    # SwiftShader traces 32 samples on four CPU cores. Keep Top visible and
    # press it once, since every additional click restarts accumulation.
    $env:BACKPLANE_GPUI_SIZE = '950x430'
    # Studio creates the pointer targets only when rectangle probes are enabled.
    $env:BACKPLANE_GPUI_RECTS = '1'
    $env:BACKPLANE_STUDIO_TIMING = '1'
    # The regular 3D view is the default.
    $env:BACKPLANE_GPUI_LOCAL = "$dir\local.json"
    '{"board_3d":"sexyrendr"}' | Set-Content -Encoding Ascii $env:BACKPLANE_GPUI_LOCAL
    $env:BACKPLANE_SEXCRANDR_PYTHON = "$PSScriptRoot\python\python.exe"
    if (Test-Path "$PSScriptRoot\models") { $env:KICAD10_3DMODEL_DIR = "$PSScriptRoot\models" }
    if (Test-Path "$PSScriptRoot\vk_swiftshader_icd.json") {
        $env:VK_DRIVER_FILES = "$PSScriptRoot\vk_swiftshader_icd.json"
        $env:VK_ICD_FILENAMES = $env:VK_DRIVER_FILES
    }
    '[{"select":0},{"wait":2000},{"click":"rail:3D","within":30000},{"wait":40000},{"pointer":"studio:top"},{"wait":330000}]' | Set-Content -Encoding Ascii "$dir\script.json"
}
# Match std::fs::canonicalize on a local Windows drive.
Add-Type -TypeDefinition @'
public static class ProjectPipe {
    public static string Name(string path) {
        ulong h = 0xcbf29ce484222325UL;
        foreach (byte b in System.Text.Encoding.UTF8.GetBytes(path))
            h = unchecked((h ^ b) * 0x100000001b3UL);
        return "backplane-blood-" + h.ToString("x16");
    }
}
'@
$name = [ProjectPipe]::Name("\\?\$project")
Write-Output "Desktop session $((Get-Process -Id $PID).SessionId) expects $name"
$hub = $null
$app = $null
$pipe = $null
$passed = $false
try {
    $hub = Start-Process "$PSScriptRoot\backplane-hub.exe" -ArgumentList "--home `"$dir\hub`" --host 127.0.0.1 --port $port --no-tailscale --foreground" -WorkingDirectory $cwd -PassThru -RedirectStandardError "$dir\hub.log"
    # The token is written before the hub opens its WebSocket listener.
    $hello = $null
    $deadline = [DateTime]::UtcNow.AddSeconds(30)
    do {
        if ($hub.HasExited) { throw "Hub exited $($hub.ExitCode) during startup" }
        if (Test-Path -LiteralPath "$dir\hub\token") {
            try {
                $hello = Invoke-RestMethod "http://127.0.0.1:$port/hello" -TimeoutSec 2
                if ($hello) { break }
            } catch { }
        }
        Start-Sleep -Milliseconds 200
    } while ([DateTime]::UtcNow -lt $deadline)
    if (!$hello) { throw 'Hub did not answer /hello before the deadline' }
    if ($Document -eq 'studio' -and (Test-Path "$PSScriptRoot\scripts\winvm\blood-probe.mjs")) {
        $ErrorActionPreference = 'Continue'
        $scene = & "$PSScriptRoot\test\bun.exe" "$PSScriptRoot\scripts\winvm\blood-probe.mjs" $port "$dir\hub\token" $root --studio 2>&1
        $ErrorActionPreference = 'Stop'
        if ($LASTEXITCODE) { throw "Studio prep: $scene" }
        Write-Output $scene
    }
    if ($Document -eq 'studio') {
        $ErrorActionPreference = 'Continue'
        $dock = & $env:BACKPLANE_SEXCRANDR_PYTHON "$PSScriptRoot\blood-dock.py" $port $dir 2>&1
        $ErrorActionPreference = 'Stop'
        if ($LASTEXITCODE) { throw "3D docking: $dock" }
        Write-Output $dock
        $passed = $true
        return
    }
    $app = Start-Process "$PSScriptRoot\backplane-gpui.exe" -ArgumentList "--url http://127.0.0.1:$port --token-file `"$dir\hub\token`" --script `"$dir\script.json`" --exit-after 390" -WorkingDirectory $cwd -PassThru -RedirectStandardError "$dir\client.log"
    # Keep a process handle so ExitCode remains available after early startup failures.
    $null = $app.Handle
    $pipe = [IO.Pipes.NamedPipeClientStream]::new('.', $name, 'InOut', 'Asynchronous')
    $connect = $pipe.ConnectAsync(310000)
    while (!$connect.Wait(200)) {
        if ($app.HasExited) { throw ("Client exited before opening the editor pipe (0x{0:X8})" -f $app.ExitCode) }
    }
    $bytes = [Text.Encoding]::UTF8.GetBytes('{"id":1,"cmd":"ping"}' + "`n")
    $pipe.Write($bytes,0,$bytes.Length)
    $reader = [IO.StreamReader]::new($pipe)
    $reply = $reader.ReadLineAsync()
    if (!$reply.Wait(30000) -or ($reply.Result | ConvertFrom-Json).result -ne 'pong') { throw 'No editor pong' }
    # The hub uses one connection for multiple commands, separated by UI work.
    function Read-EditorReply([int]$Id, [string]$Command, [hashtable]$Params) {
        $request = @{id=$Id;cmd=$Command;document=$Document;params=$Params} | ConvertTo-Json -Compress
        $bytes = [Text.Encoding]::UTF8.GetBytes($request + "`n")
        $pipe.Write($bytes,0,$bytes.Length)
        $reply = $reader.ReadLineAsync()
        if (!$reply.Wait(30000) -or !$reply.Result) { throw "No $Command reply on existing pipe" }
        $response = $reply.Result | ConvertFrom-Json
        if ($response.id -ne $Id) { throw "Incorrect reply id $($response.id)" }
        if (!$response.ok) {
            if ($Command -eq 'review.get' -and $response.error -eq "$Document is not open") { return $null }
            throw "Invalid $Command reply $($reply.Result)"
        }
        return $response.result
    }
    $deadline = [DateTime]::UtcNow.AddSeconds(45)
    $id = 1
    do {
        Start-Sleep -Milliseconds 500
        $id++
        $frame = Read-EditorReply $id 'review.get' @{frame_stats_only=$true}
        if ($frame.complete -and $frame.presented -gt 0) { break }
        if ([DateTime]::UtcNow -ge $deadline) { throw "No complete $Document frame" }
    } while ($true)
    # Initial presentation can precede the first full viewport measurement.
    for ($attempt=0; $attempt -lt 5; $attempt++) {
        Start-Sleep -Seconds 1
        $id++
        $camera = Read-EditorReply $id 'camera.get' @{}
        $viewport = $camera.viewport_px
        if ($camera.px_per_mm -gt 0.001 -and $viewport.Count -eq 2 -and $viewport[0] -gt 1 -and $viewport[1] -gt 1) { break }
    }
    if ($camera.center_mm.Count -ne 2 -or !($camera.px_per_mm -gt 0)) { throw 'Invalid camera' }
    if ($Document -eq 'sch' -and (Test-Path "$root\probe.txt")) {
        $fixture = (Get-Content "$root\probe.txt" -First 1).Split('|')
        Write-Output "Auto-fit $Document $($camera.px_per_mm) px/mm"
        $ErrorActionPreference = 'Continue'
        $raw = & "$PSScriptRoot\test\bun.exe" "$PSScriptRoot\scripts\winvm\blood-probe.mjs" $port "$dir\hub\token" $root @fixture 2>&1
        $ErrorActionPreference = 'Stop'
        if ($LASTEXITCODE) {
            $reason = ($raw | ForEach-Object { "$_" } | Select-Object -Last 10) -join ' '
            throw "Hub selection failed: $($reason.Substring(0,[Math]::Min(400,$reason.Length)))"
        }
        $want = $raw | ConvertFrom-Json
        $selected = Read-EditorReply ($id+1) 'selection.get' @{}
        $focus = $selected.children[0]
        if ($selected.uuids.Count -or $selected.children.Count -ne 1 -or $focus.parent -ne $want.parent -or $focus.number -ne $want.number) {
            throw "Wrong pin selected for $($want.pin)"
        }
        $actual = Read-EditorReply ($id+2) 'camera.get' @{}
        if ([Math]::Abs($actual.center_mm[0] - $want.x) -gt 1e-5 -or [Math]::Abs($actual.center_mm[1] - $want.y) -gt 1e-5 -or $actual.px_per_mm -ne 40) {
            throw "Wrong camera for $($want.pin): $($actual | ConvertTo-Json -Compress)"
        }
        Write-Output "Pin verified $($want.pin) at $($actual.center_mm) zoom=$($actual.px_per_mm)"
    }
    if ($viewport.Count -ne 2 -or $viewport[0] -le 1 -or $viewport[1] -le 1) {
        throw "No measured $Document canvas viewport in camera.get"
    }
    if ($camera.px_per_mm -le 0.001) { throw "Auto-fit stuck at minimum zoom on $Document" }
    $expected = "+blood at $PSScriptRoot\kicad-blood\blood-kicad-cli.exe;"
    if (!(Select-String -Quiet -SimpleMatch -Path "$dir\hub.log" -Pattern $expected)) {
        throw "Hub did not discover $expected"
    }
    $passed = $true
    Write-Output "Desktop verified $root $Document viewport=$($viewport -join 'x') items=$($frame.items) presented=$($frame.presented) camera=$($camera.px_per_mm) px/mm"
} catch {
    Write-Output "Desktop failure for $name on $project : $($_.Exception.GetBaseException().Message)"
    [IO.Directory]::GetFiles('\\.\pipe\') | Where-Object { $_ -match 'backplane-blood-' }
    throw
} finally {
    if ($pipe) { $pipe.Dispose() }
    foreach ($p in @($app,$hub)) {
        if ($p -and !$p.HasExited) {
            # Stop only the test process tree. Children inherit the log handles.
            & taskkill.exe /PID $p.Id /T /F | Out-Null
            if (!$p.WaitForExit(5000)) { $p.Kill(); $p.WaitForExit() }
        }
    }
    if (!$passed -and (Test-Path "$dir\client.log")) {
        Get-Content "$dir\client.log" | Where-Object {
            $_ -notmatch '^GPUI_RECT|^GPUI_METRIC \{"controls"' -and
            $_ -match 'first_frame|script|select|click|rail:|ui:Edit|blood|kicad|error|panic|status|failed'
        } | Select-Object -Last 14 | ForEach-Object { $_.Substring(0,[Math]::Min(150,$_.Length)) }
    }
    if (!$passed -and (Test-Path "$dir\hub.log")) {
        Select-String -Path "$dir\hub.log" -Pattern 'blood|kicad|error' | Select-Object -Last 4 | ForEach-Object { $_.Line }
    }
    # Helper processes may still be releasing handles after the hub exits.
    for ($attempt = 0; $attempt -lt 20; $attempt++) {
        try { Remove-Item -LiteralPath $dir -Recurse -Force; break }
        catch {
            if ($attempt -eq 19) { Write-Output "Cleanup failure: $($_.Exception.Message)"; throw }
            Start-Sleep -Milliseconds 500
        }
    }
}

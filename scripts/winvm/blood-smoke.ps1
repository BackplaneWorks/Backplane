# Run in a fresh 64-bit powershell.exe process against a packaged Windows cut.
param(
    [Parameter(Mandatory)][string]$Bin,
    [Parameter(Mandatory)][string]$Board
)
$ErrorActionPreference = 'Stop'
# Require discovery from the cut, without a test or developer runtime override.
foreach ($key in 'BACKPLANE_PREFIX','BACKPLANE_BUILDS','BACKPLANE_KICAD_BLOOD','BACKPLANE_KICAD_CLI','BACKPLANE_KICAD_ENGINE','KICAD_CLI','KICAD_BLOOD_LIB','KICAD_API_DESCRIPTOR','BLOOD_KICAD_BRIDGE') {
    Remove-Item "Env:$key" -ErrorAction SilentlyContinue
}
$runtime = Join-Path (Resolve-Path -LiteralPath $Bin).Path 'kicad-blood'
$work = Join-Path ([IO.Path]::GetTempPath()) ("Blood smoke " + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
$server = $null
$pipe = $null
try {
    $pcb = Join-Path $work 'Test board.kicad_pcb'
    Copy-Item -LiteralPath $Board -Destination $pcb
    foreach ($ext in 'kicad_pro','kicad_dru') {
        $source = [IO.Path]::ChangeExtension($Board, $ext)
        if (Test-Path -LiteralPath $source) {
            Copy-Item -LiteralPath $source -Destination ([IO.Path]::ChangeExtension($pcb, $ext))
        }
    }
    $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
    $env:APPDATA = "$work\Roaming"
    $env:LOCALAPPDATA = "$work\Local"
    $env:BACKPLANE_AGENTS = New-Item -ItemType Directory -Path "$work\agents" | Select-Object -ExpandProperty FullName
    $env:BACKPLANE_NO_UPDATE = '1'
    $port = Get-Random -Minimum 18000 -Maximum 32000
    $hub = Start-Process "$Bin\backplane-hub.exe" -NoNewWindow -PassThru -RedirectStandardError "$work\hub.log" -WorkingDirectory $work `
        -ArgumentList "--home `"$work\hub`" --host 127.0.0.1 --port $port --no-tailscale --foreground"
    try {
        for ($attempt = 0; $attempt -lt 100; ++$attempt) {
            if ($hub.HasExited) { throw "Hub exited $($hub.ExitCode)" }
            if (Test-Path -LiteralPath "$work\hub\token") {
                try {
                    $hello = Invoke-RestMethod "http://127.0.0.1:$port/hello" -TimeoutSec 2
                    if ($hello) { break }
                } catch { }
            }
            Start-Sleep -Milliseconds 200
        }
        if (!$hello -or $hub.HasExited) { throw 'Hub failed to answer /hello' }
        Write-Output 'Hub answered /hello'
        $expected = "+blood at $runtime\blood-kicad-cli.exe;"
        for ($attempt = 0; $attempt -lt 100; ++$attempt) {
            if (Select-String -Quiet -SimpleMatch -Path "$work\hub.log" -Pattern $expected) { break }
            Start-Sleep -Milliseconds 100
        }
        if ($attempt -eq 100) { throw "Hub did not discover $expected" }
        Write-Output "Hub discovered $expected"
    } finally {
        if (!$hub.HasExited) { $hub.Kill(); $hub.WaitForExit() }
        Get-Content "$work\hub.log" -Tail 10
    }
    & "$runtime\blood-kicad-cli.exe" version
    if ($LASTEXITCODE -ne 0) { throw "Blood CLI exited $LASTEXITCODE" }

    $report = Join-Path $work 'drc.rpt'
    & "$runtime\blood-kicad-cli.exe" pcb drc --output $report $pcb
    if ($LASTEXITCODE -ne 0 -or !(Get-Item -LiteralPath $report).Length) { throw 'Blood DRC report missing' }

    # Use the full library path so a globally installed DLL cannot satisfy the test.
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class BloodProbe {
    [DllImport("BLOOD_DLL")] public static extern uint kb_abi_version();
    [DllImport("BLOOD_DLL")] public static extern int kb_doc_open(byte[] path, UIntPtr size, out ulong doc);
    [DllImport("BLOOD_DLL")] public static extern int kb_doc_close(ulong doc);
}
'@.Replace('BLOOD_DLL', (Join-Path $runtime 'kicad_blood.dll').Replace('\','\\'))
    if ([BloodProbe]::kb_abi_version() -ne 1) { throw 'Unknown Blood ABI' }
    $bytes = [Text.Encoding]::UTF8.GetBytes($pcb)
    [uint64]$doc = 0
    if ([BloodProbe]::kb_doc_open($bytes, [UIntPtr]::new([uint64]$bytes.Length), [ref]$doc) -ne 1) {
        throw 'Blood DLL failed to open the copied PCB'
    }
    if ([BloodProbe]::kb_doc_close($doc) -ne 1) { throw 'Blood DLL close failed' }
    Write-Output 'Blood DLL opened and closed the PCB'

    $name = "bp-blood-$([guid]::NewGuid().ToString('N'))"
    $server = Start-Process "$runtime\kicad-blood-ipc.exe" -NoNewWindow -PassThru -WorkingDirectory $work `
        -ArgumentList "--socket $name --parent-pid $PID --idle-exit 45 `"$pcb`""
    $pipe = [IO.Pipes.NamedPipeClientStream]::new('.', $name, 'InOut', 'Asynchronous')
    $connect = $pipe.ConnectAsync(30000)
    while (!$connect.Wait(200)) {
        if ($server.HasExited) { throw "IPC server exited $($server.ExitCode) before connecting" }
    }
    $pipe.Write([byte[]](0,83,80,0,0,48,0,0),0,8)
    $reply = [byte[]]::new(8)
    for ($i = 0; $i -lt 8; $i += $read.Result) {
        $read = $pipe.ReadAsync($reply,$i,8-$i)
        if (!$read.Wait(5000) -or !$read.Result) { throw 'Incomplete NNG greeting' }
    }
    if ([BitConverter]::ToString($reply) -ne '00-53-50-00-00-31-00-00') { throw 'Invalid NNG REP0 greeting' }
    Write-Output 'Blood named pipe completed the NNG handshake'
} finally {
    if ($pipe) { $pipe.Dispose() }
    if ($server -and !$server.HasExited) { $server.Kill(); $server.WaitForExit() }
    Remove-Item -LiteralPath $work -Recurse -Force
}

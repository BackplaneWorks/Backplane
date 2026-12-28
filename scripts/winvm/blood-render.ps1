# Run in a fresh 64-bit Windows PowerShell process against a packaged cut.
# Checks untextured geometry. Without model libraries Blood uses footprint proxies.
param(
    [Parameter(Mandatory)][string]$Bin,
    [Parameter(Mandatory)][string]$Board,
    [Parameter(Mandatory)][string]$Output,
    [string]$AssemblyOutput
)
$ErrorActionPreference = 'Stop'
$Bin = (Resolve-Path -LiteralPath $Bin).Path
$work = Join-Path ([IO.Path]::GetTempPath()) ("Blood render " + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
$pushed = $false
try {
    Copy-Item -LiteralPath $Board -Destination "$work\board.kicad_pcb"
    $withModels = Test-Path -LiteralPath "$Bin\models"
    if ($withModels) {
        $env:KICAD10_3DMODEL_DIR = "$Bin\models"
        $project = Split-Path -Parent $Board
        foreach ($folder in '3d','easyeda2kicad.3dshapes') {
            if (Test-Path -LiteralPath "$project\$folder") {
                Copy-Item -LiteralPath "$project\$folder" -Destination "$work\$folder" -Recurse
            }
        }
    }
    $stream = Test-Path -LiteralPath "$Bin\OpenImageDenoise.dll"
    if ($stream) { $python = (Get-Command python.exe -CommandType Application -ErrorAction Stop).Source }
    # Keep both PATH and the working directory free of the packaged helper.
    $Output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)
    if ($AssemblyOutput) { $AssemblyOutput = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($AssemblyOutput) }
    Remove-Item Env:BACKPLANE_STEP2GLB -ErrorAction SilentlyContinue
    $cwd = New-Item -ItemType Directory -Path "$work\empty"
    Push-Location -LiteralPath $cwd.FullName
    $pushed = $true
    $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
    Remove-Item Env:BLOOD_KICAD_BRIDGE -ErrorAction SilentlyContinue
    & "$Bin\kicad-blood\blood-kicad-cli.exe" pcb export glb --board-only -o "$work\board.glb" "$work\board.kicad_pcb"
    if ($LASTEXITCODE -ne 0) { throw "Blood GLB export failed ($LASTEXITCODE)" }

    # Derive the camera bounds from the exported mesh. GLB uses metres.
    $bytes = [IO.File]::ReadAllBytes("$work\board.glb")
    if ([BitConverter]::ToUInt32($bytes,0) -ne 0x46546c67) { throw 'Invalid GLB' }
    $json = [Text.Encoding]::UTF8.GetString($bytes,20,[BitConverter]::ToInt32($bytes,12)) | ConvertFrom-Json
    $position = $json.meshes[0].primitives[0].attributes.POSITION
    $bounds = $json.accessors[$position]
    $lo = $bounds.min
    $hi = $bounds.max
    if ($lo.Count -ne 3 -or $hi.Count -ne 3 -or $bounds.count -lt 3) { throw 'Missing position bounds' }
    $manifest = @{
        board_size_mm = @((1000*($hi[0]-$lo[0])), (1000*($hi[2]-$lo[2])))
        board_center_mm = @((500*($hi[0]+$lo[0])), (500*($hi[2]+$lo[2])))
        board_y_mm = @((1000*$lo[1]), (1000*$hi[1]))
        assets = @{board_glb = 'board.glb'}
    }
    $manifest | ConvertTo-Json | Set-Content -Encoding Ascii "$work\scene.json"
    & "$Bin\backplane-sexcrandr.exe" --headless --scene "$work\scene.json" --out "$work\render.png" --width 512 --height 384 --samples 1 --no-mat --no-dof
    if ($LASTEXITCODE -ne 0) { throw "SexyRendr failed ($LASTEXITCODE)" }
    Add-Type -AssemblyName System.Drawing
    $image = [Drawing.Bitmap]::new("$work\render.png")
    try {
        if ($image.Width -ne 512 -or $image.Height -ne 384) { throw 'Wrong render dimensions' }
        $colors = [Collections.Generic.HashSet[int]]::new()
        for ($y = 0; $y -lt 384; $y += 8) {
            for ($x = 0; $x -lt 512; $x += 8) {
                [void]$colors.Add($image.GetPixel($x,$y).ToArgb())
            }
        }
        if ($colors.Count -lt 8) { throw 'Render appears blank' }
        Write-Output "Rendered $($bounds.count) vertices, $($colors.Count) sampled colors"
    } finally { $image.Dispose() }
    Copy-Item -LiteralPath "$work\render.png" -Destination $Output
    if ($AssemblyOutput) {
        & "$Bin\kicad-blood\blood-kicad-cli.exe" pcb export glb --no-board-body --subst-models --force --no-dnp -o "$work\components.glb" "$work\board.kicad_pcb"
        if ($LASTEXITCODE -ne 0) { throw "Blood component export failed ($LASTEXITCODE)" }
        $bytes = [IO.File]::ReadAllBytes("$work\components.glb")
        if ([BitConverter]::ToUInt32($bytes,0) -ne 0x46546c67) { throw 'Invalid component GLB' }
        $parts = [Text.Encoding]::UTF8.GetString($bytes,20,[BitConverter]::ToInt32($bytes,12)) | ConvertFrom-Json
        if (!$parts.nodes.Count -or !$parts.meshes.Count) { throw 'Missing component geometry' }
        $boxes = 0
        foreach ($mesh in $parts.meshes) {
            if ($mesh.primitives.Count -ne 1) { continue }
            $prim = $mesh.primitives[0]
            if ($parts.accessors[$prim.attributes.POSITION].count -eq 24 -and $parts.accessors[$prim.indices].count -eq 36) { ++$boxes }
        }
        Write-Output "Component GLB has $($parts.nodes.Count) nodes and $boxes possible proxy meshes"
        if ($withModels -and $boxes) { throw 'Unexpected proxy geometry with STEP models staged' }
        & "$Bin\backplane-sexcrandr.exe" --headless --scene "$work\scene.json" --out "$work\assembly.png" --width 512 --height 384 --samples 1 --no-mat --no-dof
        if ($LASTEXITCODE -ne 0) { throw "Assembly render failed ($LASTEXITCODE)" }
        if ($stream) {
            & $python -X utf8 "$PSScriptRoot\blood-stream.py" "$Bin\backplane-sexcrandr.exe" "$work\scene.json"
            if ($LASTEXITCODE -ne 0) { throw "Stream check failed ($LASTEXITCODE)" }
        }
        $bare = [Drawing.Bitmap]::new("$work\render.png")
        $assembly = [Drawing.Bitmap]::new("$work\assembly.png")
        try {
            $changed = 0
            for ($y = 0; $y -lt 384; $y += 4) {
                for ($x = 0; $x -lt 512; $x += 4) {
                    $a = $assembly.GetPixel($x,$y)
                    $b = $bare.GetPixel($x,$y)
                    if ([Math]::Abs([int]$a.R-$b.R) + [Math]::Abs([int]$a.G-$b.G) + [Math]::Abs([int]$a.B-$b.B) -gt 60) { ++$changed }
                }
            }
            if ($changed -lt 16) { throw 'Components did not visibly change the render' }
            Write-Output "Assembly with $($parts.nodes.Count) nodes, $changed changed samples"
        } finally { $assembly.Dispose(); $bare.Dispose() }
        Copy-Item -LiteralPath "$work\assembly.png" -Destination $AssemblyOutput
    }
} finally {
    if ($pushed) { Pop-Location }
    Remove-Item -LiteralPath $work -Recurse -Force
}

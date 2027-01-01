# setup-smoke.ps1 SETUP TAG [PREFIX]: Backplane-Setup.exe on a machine with no Backplane (a throwaway runner: it removes the install again). Installs silently,
# checks the layout and Windows' list of installed apps, runs the installed guard's hub, uninstalls, and checks what must be gone and what must stay.
param([Parameter(Mandatory)][string]$Setup, [Parameter(Mandatory)][string]$Tag, [string]$Prefix)
$ErrorActionPreference = 'Continue'
# PREFIX: a folder that is not there yet, for an install with BACKPLANE_PREFIX
if ($Prefix) { if (Test-Path $Prefix) { "FAIL $Prefix is there already"; exit 2 }; $env:BACKPLANE_PREFIX = $Prefix }
$P = if ($Prefix) { $Prefix } else { "$env:LOCALAPPDATA\Backplane" }; $H = "$env:APPDATA\Backplane\hub"; $lnk = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Backplane.lnk"
$K = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Backplane'; $script:bad = 0
function check($what, $ok) { if ($ok) { "ok   $what" } else { "FAIL $what"; $script:bad++ } }
if ((Test-Path "$P\builds") -or (Test-Path $H)) { "FAIL Backplane is installed here already; this test removes an install, so it only runs on a clean machine"; exit 2 }
$t = [Diagnostics.Stopwatch]::StartNew(); $i = Start-Process $Setup '/S' -PassThru -Wait; "installed in $([int]$t.Elapsed.TotalSeconds) s"
check "the setup answers 0 ($($i.ExitCode))" ($i.ExitCode -eq 0)
check "CURRENT is $Tag" ((Get-Content "$P\CURRENT" -EA SilentlyContinue) -eq $Tag)
check 'the guard, the build and its helpers are in place' (-not ('backplane.exe', 'Uninstall.exe', "builds\$Tag\backplane-hub.exe", "builds\$Tag\backplane-gpui.exe", "builds\$Tag\libcef.dll", "builds\$Tag\assets\icons.json" | ? { -not (Test-Path "$P\$_") }))
check 'the Start-menu entry opens the guard' ((Test-Path $lnk) -and (New-Object -ComObject WScript.Shell).CreateShortcut($lnk).TargetPath -ieq "$P\backplane.exe")
check 'Windows lists it among the installed apps' ((Get-ItemProperty $K -EA SilentlyContinue).DisplayName -eq 'Backplane')
check 'a silent install opens nothing' (-not (Get-Process backplane-gpui, backplane-hub -EA SilentlyContinue | ? { $_.Path -and $_.Path.StartsWith("$P\", 'OrdinalIgnoreCase') }))
check 'no unpacked copy is left in the temporary folder' (-not (Get-ChildItem $env:TEMP -Directory -Filter 'ns*.tmp' -EA SilentlyContinue | ? { Test-Path "$($_.FullName)\app" }))
$null = Start-Process "$P\backplane.exe" -ArgumentList 'hub', 'run', '--home', $H, '--port', '3800', '--builds', $P, '--', '--no-tailscale', '--foreground' -PassThru -WindowStyle Hidden
$up = $false; for ($n = 0; $n -lt 90 -and -not $up; $n++) { try { $null = Invoke-WebRequest -UseBasicParsing http://127.0.0.1:3800/hello -TimeoutSec 2; $up = $true } catch { Start-Sleep 1 } }
check "the installed guard's hub answers" $up
# what an uninstall must leave: 0.14's data and Altium runs share the folder
$keep = "$P\cygwin64\home\me\.backplane-bend\keep.txt", "$P\altium\runs\keep.txt"; $keep | % { $null = New-Item -ItemType File -Force $_ }
$u = Start-Process "$P\Uninstall.exe" '/S', "_?=$P" -PassThru -Wait
check "the uninstall answers 0 ($($u.ExitCode))" ($u.ExitCode -eq 0)
$run = Get-Process | ? { $_.Path -and $_.Path.StartsWith("$P\", 'OrdinalIgnoreCase') } | % Name
check "nothing of it runs any more ($($run -join ' '))" (-not $run)
$left = Get-ChildItem $P -Force -EA SilentlyContinue | % Name | ? { $_ -notin 'cygwin64', 'altium', 'Uninstall.exe' }   # run in place (_?=), it cannot delete itself
check "the install is gone (left: $($left -join ' '))" (-not $left)
check 'the Start-menu entry and the installed-apps entry are gone' (-not (Test-Path $lnk) -and -not (Test-Path $K))
check "the person's home, 0.14's data and Altium runs stay" ((Test-Path "$H\token") -and -not ($keep | ? { -not (Test-Path $_) }))
Remove-Item -Recurse -Force $P, "$env:APPDATA\Backplane" -EA SilentlyContinue
if ($script:bad) { "::error::$script:bad setup checks failed"; exit 1 }

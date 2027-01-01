# The CI runner and the idle watchdog on the Azure VM, by this repository's own scripts at one commit (scripts/ci-azure/vm.sh setup, as an administrator
# through Azure's run command). -Token: a runner registration token, good for an hour; it is used once here and kept nowhere.
param([string]$Commit, [string]$Token, [string]$Name, [int]$Idle, [string]$Label = 'backplane')
$ErrorActionPreference = 'Stop'
$env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine')
if ($Commit -notmatch '^[0-9a-f]{40}$') { throw 'runner.ps1: -Commit takes a full commit hash' }
$src = 'C:\bp-setup'; if (Test-Path $src) { Remove-Item -Recurse -Force $src }
git init -q $src; Set-Location $src
git fetch -q --depth 1 https://github.com/BackplaneWorks/Backplane $Commit
git checkout -q FETCH_HEAD -- scripts
$file = "$src\token"; Set-Content -LiteralPath $file -Value $Token -Encoding ascii -NoNewline
icacls $file /inheritance:r /grant:r 'SYSTEM:F' | Out-Null
& "$src\scripts\runners\setup-windows.ps1" -Apply -Desktop -Name $Name -Label $Label -CpuPct 100 -TokenFile $file
if (Test-Path $file) { Remove-Item -Force $file }
& "$src\scripts\winvm\install-idle-watchdog.ps1" -IdleMinutes $Idle
Set-Location C:\; Remove-Item -Recurse -Force $src
'bp-ok'

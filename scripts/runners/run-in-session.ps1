# The CI runner inside the desktop session of its own account, so that a job may open windows (a service has no desktop: no window can be drawn there).
# The scheduled task that setup-windows.ps1 -Desktop makes starts this when the account signs in, which Windows does by itself at boot.
param([Parameter(Mandatory)][string]$Root)
Set-Location -LiteralPath "$Root\runner"
# the Start menu opens by itself at an account's first sign-in and would lie over every window; closed, Windows starts it again in the background
Start-Sleep -Seconds 20; Get-Process StartMenuExperienceHost -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
while ($true) {   # run.cmd ends when the runner has updated itself or was told to stop: start it again, as a service would be
  & cmd.exe /d /c .\run.cmd *>> "$Root\cache\runner.log"
  if ((Get-Item -LiteralPath "$Root\cache\runner.log").Length -gt 20MB) { Move-Item -Force -LiteralPath "$Root\cache\runner.log" -Destination "$Root\cache\runner.log.1" }
  Start-Sleep -Seconds 10
}

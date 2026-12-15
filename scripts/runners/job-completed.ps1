# A Windows CI runner's job-completed hook (ACTIONS_RUNNER_HOOK_JOB_COMPLETED): scripts/runners/job-completed.sh's rules. The checkout is deleted
# whole and the job's temp directory emptied, so nothing a job wrote (a git hook, a .git\config, a build script) is there for the next one. sccache
# under BP_CI_CACHE carries over (it holds itself under SCCACHE_CACHE_SIZE); a Windows runner keeps no target\ outside the checkout.
# It deletes only below the runner's own _work directory, never through a link, and never fails the job.
$ErrorActionPreference = 'SilentlyContinue'
function Test-BelowWork([string]$p) {
  if (-not $p -or -not (Test-Path -LiteralPath $p -PathType Container)) { return $false }
  $item = Get-Item -LiteralPath $p -Force
  if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { return $false }
  return $item.FullName -match '[\\/]_work[\\/].+'
}
if (Test-BelowWork $env:GITHUB_WORKSPACE) {
  # cmd's rd removes read-only files and long paths that Remove-Item stops at, and does not follow a junction
  cmd /c rd /s /q "$env:GITHUB_WORKSPACE" 2>$null
  if (-not (Test-Path -LiteralPath $env:GITHUB_WORKSPACE)) { Write-Output "job-completed: removed the checkout $env:GITHUB_WORKSPACE" }
}
if (Test-BelowWork $env:RUNNER_TEMP) {
  Get-ChildItem -LiteralPath $env:RUNNER_TEMP -Force | ForEach-Object {
    if ($_.PSIsContainer) { cmd /c rd /s /q "$($_.FullName)" 2>$null } else { Remove-Item -LiteralPath $_.FullName -Force }
  }
}
exit 0

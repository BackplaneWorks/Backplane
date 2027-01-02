# A Windows CI runner's job-completed hook (ACTIONS_RUNNER_HOOK_JOB_COMPLETED): scripts/runners/job-completed.sh's rules. The checkout is deleted
# whole and the job's temp directory emptied, so nothing a job wrote (a git hook, a .git\config, a build script) is there for the next one. sccache
# is not used on Windows; each crate's target\ is moved out of the checkout into this runner's directory under BP_CI_CACHE first, where
# .github/actions/rust-env finds it for the next job, unless the disk has under BP_CI_MIN_FREE_GB (50) free: then this runner's all go.
# It deletes only below the runner's own _work and BP_CI_CACHE directories, never through a link, and never fails the job.
$ErrorActionPreference = 'SilentlyContinue'
function Test-BelowWork([string]$p) {
  if (-not $p -or -not (Test-Path -LiteralPath $p -PathType Container)) { return $false }
  $item = Get-Item -LiteralPath $p -Force
  if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { return $false }
  return $item.FullName -match '[\\/]_work[\\/].+'
}
function Test-RealDir([string]$p) {
  $item = Get-Item -LiteralPath $p -Force
  return $item -and $item.PSIsContainer -and -not ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)
}
if ((Test-BelowWork $env:GITHUB_WORKSPACE) -and $env:BP_CI_CACHE -and $env:RUNNER_NAME) {
  $mine = Join-Path $env:BP_CI_CACHE "target\$env:RUNNER_NAME"
  foreach ($crate in Get-ChildItem -LiteralPath (Join-Path $env:GITHUB_WORKSPACE 'native') -Directory -Force) {
    $target = Join-Path $crate.FullName 'target'; $keep = Join-Path $mine "native\$($crate.Name)"
    if (-not (Test-RealDir $crate.FullName) -or -not (Test-RealDir $target)) { continue }
    if (Test-Path -LiteralPath $keep) { cmd /c rd /s /q "$keep" 2>$null }
    New-Item -ItemType Directory -Force (Split-Path $keep) | Out-Null
    Move-Item -LiteralPath $target -Destination $keep
  }
  $min = if ($env:BP_CI_MIN_FREE_GB) { [int]$env:BP_CI_MIN_FREE_GB } else { 50 }
  $free = [IO.DriveInfo]::new([IO.Path]::GetPathRoot($env:BP_CI_CACHE)).AvailableFreeSpace / 1GB
  if ($free -lt $min -and (Test-Path -LiteralPath $mine)) { cmd /c rd /s /q "$mine" 2>$null; Write-Output "job-completed: $([int]$free) GB free: dropped this runner's target directories" }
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

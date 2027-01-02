# A Windows runner's job-started hook (<runner>\.env: ACTIONS_RUNNER_HOOK_JOB_STARTED=<this file>): scripts/runner-guard.sh's rules, for a runner
# without sh. Change both together (test/runner-guard.sh runs the same cases against each). (docs/ci.md, docs/release-runners.md)
# Roles: the words in runner-guard.roles beside this file (absent: "release nightly"; an empty file takes nothing; a runner-guard.release-only file
# is the older way to say "release" alone, as on bp-winbuild). What each role takes from BackplaneWorks/Backplane:
#   nightly     nightly.yml on main: schedule, by hand
#   release     release.yml: a v* tag's push; main or a release/<name> branch by hand
#               e2e-linux.yml: main, by hand
#   ops         kicad-pins.yml: main, by hand; ci-watchdog.yml: main (schedule, by hand)
#   testflight  testflight.yml: main (push, by hand), a v* tag's push
#   ci          ci.yml, studio-live-e2e.yml, windows-install.yml: main (push, by hand); browser-e2e.yml, e2e-sizes.yml: main (schedule, by hand); all
#               five for a pull request whose head is in this repository and whose author is a person (GITHUB_EVENT_PATH).
#               e2e-macos.yml, windows-debug.yml, windows-rc.yml: main, by hand
$r = "$env:GITHUB_WORKFLOW_REF"; $e = "$env:GITHUB_EVENT_NAME"; $repo = 'BackplaneWorks/Backplane'; $w = "$repo/.github/workflows"
$ord = [StringComparison]::Ordinal
if (Test-Path (Join-Path $PSScriptRoot 'runner-guard.release-only')) { $roles = @('release') }
elseif (Test-Path (Join-Path $PSScriptRoot 'runner-guard.roles')) { $roles = @("$(Get-Content -Raw (Join-Path $PSScriptRoot 'runner-guard.roles'))" -split '\s+' | Where-Object { $_ }) }
else { $roles = @('release', 'nightly') }
function Has([string]$role) { return $roles -ccontains $role }
function Under([string]$prefix) { return $r.StartsWith($prefix, $ord) -and $r.Length -gt $prefix.Length }

# Is this pull_request's head in this repository, by a person? Fails closed: no payload, bad JSON, a fork, a bot.
function Test-SameRepoPr {
  try {
    $pr = (Get-Content -Raw -LiteralPath "$env:GITHUB_EVENT_PATH" -ErrorAction Stop | ConvertFrom-Json -ErrorAction Stop).pull_request
    return ($pr.head.repo.full_name -ceq $repo) -and ($pr.base.repo.full_name -ceq $repo) -and ($pr.head.repo.fork -is [bool]) -and
      (-not $pr.head.repo.fork) -and ($pr.user.type -ceq 'User') -and ("$($pr.user.login)".Length -gt 0) -and (-not "$($pr.user.login)".EndsWith('[bot]', $ord))
  } catch { return $false }
}

$ok = $false
if ("$env:GITHUB_REPOSITORY" -ceq $repo -and $r -cnotmatch '[^A-Za-z0-9._/@-]') {   # a ref with anything else in it is refused outright
  if ((Has 'nightly') -and ($e -ceq 'schedule' -or $e -ceq 'workflow_dispatch') -and $r -ceq "$w/nightly.yml@refs/heads/main") { $ok = $true }
  if ((Has 'release') -and $e -ceq 'push' -and (Under "$w/release.yml@refs/tags/v")) { $ok = $true }
  if ((Has 'release') -and $e -ceq 'workflow_dispatch' -and ($r -ceq "$w/release.yml@refs/heads/main" -or (Under "$w/release.yml@refs/heads/release/"))) { $ok = $true }
  if ((Has 'release') -and $e -ceq 'workflow_dispatch' -and $r -ceq "$w/e2e-linux.yml@refs/heads/main") { $ok = $true }
  if ((Has 'ops') -and $e -ceq 'workflow_dispatch' -and $r -ceq "$w/kicad-pins.yml@refs/heads/main") { $ok = $true }
  if ((Has 'ops') -and ($e -ceq 'schedule' -or $e -ceq 'workflow_dispatch') -and $r -ceq "$w/ci-watchdog.yml@refs/heads/main") { $ok = $true }
  if ((Has 'testflight') -and ($e -ceq 'push' -or $e -ceq 'workflow_dispatch') -and $r -ceq "$w/testflight.yml@refs/heads/main") { $ok = $true }
  if ((Has 'testflight') -and $e -ceq 'push' -and (Under "$w/testflight.yml@refs/tags/v")) { $ok = $true }
  $pushed = "$w/ci.yml", "$w/studio-live-e2e.yml", "$w/windows-install.yml"; $nightly = "$w/browser-e2e.yml", "$w/e2e-sizes.yml"
  $byHand = "$w/e2e-macos.yml", "$w/windows-debug.yml", "$w/windows-rc.yml"
  if ((Has 'ci') -and $r.EndsWith('@refs/heads/main', $ord)) {
    $file = $r.Substring(0, $r.Length - '@refs/heads/main'.Length)
    if ($pushed -ccontains $file -and ($e -ceq 'push' -or $e -ceq 'workflow_dispatch')) { $ok = $true }
    if ($nightly -ccontains $file -and ($e -ceq 'schedule' -or $e -ceq 'workflow_dispatch')) { $ok = $true }
    if ($byHand -ccontains $file -and $e -ceq 'workflow_dispatch') { $ok = $true }
  }
  if ((Has 'ci') -and $e -ceq 'pull_request' -and $r -cmatch '^([^@]+)@refs/pull/.+/merge$' -and (($pushed + $nightly) -ccontains $Matches[1]) -and (Test-SameRepoPr)) { $ok = $true }
}
if (-not $ok) { [Console]::Error.WriteLine("this runner (roles: $($roles -join ' ')) refuses $e $r ($env:GITHUB_REPOSITORY): see scripts/runner-guard.ps1 for what each role takes"); exit 1 }
exit 0

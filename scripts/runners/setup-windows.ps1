# Windows CI runner for a self-hosted Windows machine: a GitHub Actions runner as a Windows service that takes ci.yml's Windows jobs
# (docs/ci.md). Run in an elevated PowerShell on the machine, from a checkout or a copy of scripts\ (runner-guard.ps1 is taken from beside it).
#
#   setup-windows.ps1 [options]            say what would be done; every file it would install goes to a staging directory
#   setup-windows.ps1 -Apply [options]     do it. Safe to run again: whatever is in place at its pinned version is kept.
#   setup-windows.ps1 -Status              the service, the registration, the disk
#   setup-windows.ps1 -Apply -Uninstall    stop and remove the service (-TokenFile: also unregister); the account and -Root stay
#
# What it sets up:
#   * a local account of its own (-User, bp-ci): a standard user, not an administrator, with a random password that is used once to install the
#     service and kept nowhere. A job runs as it, so it cannot read the person's profile, tokens or keys.
#   * the runner in -Root\runner (C:\bp-ci), labels self-hosted, windows, x64, backplane, backplane-main, role `ci` only (runner-guard.ps1): main and this
#     repository's own pull requests, never a fork's, never a release (that is scripts\winvm\release-runner-setup.ps1's runner).
#   * hooks in -Root\hooks that the account can read and not change: runner-guard.ps1 with its roles file (job started), job-completed.ps1 (the
#     checkout is deleted after every job). The runner's .env, which names them, is closed to the account the same way.
#   * the guardrail: the runner and everything it starts run at below-normal priority (inherited by every child), and cargo uses -CpuPct of the
#     cores (75), so the machine stays usable while a job runs.
#   * sccache and rustup under -Root (pinned sha256), cache in -Root\cache.
# -Desktop: the runner works in the account's own desktop session, for the jobs that open a window: a service has no desktop, and there a window
#   cannot be drawn. Windows signs the account in by itself at boot (the password is kept where Windows keeps such secrets, which only
#   administrators can read), and a scheduled task starts the runner then, in place of the service. Somebody else can still switch to their own account.
# Needs, and checks for: Git for Windows (bash), Visual Studio Build Tools with the C++ workload and a Windows SDK (fxc.exe), Python 3.
# Registration needs a token only a repo admin can make; nothing is registered without -TokenFile (removed once used, never printed):
#   gh api -X POST repos/BackplaneWorks/Backplane/actions/runners/registration-token -q .token   (on a machine with gh; carry it over in a file)
param(
  [switch]$Apply,
  [switch]$Status,
  [switch]$Uninstall,
  [string]$Root = 'C:\bp-ci',
  [string]$User = 'bp-ci',
  [string]$Name = '',
  [ValidatePattern('^backplane[a-z0-9-]*$')][string]$Label = 'backplane',   # another one to try a machine before it joins the fleet
  [int]$CpuPct = 75,
  [string]$TokenFile = '',
  [switch]$Desktop,
  [string]$Stage = ''
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$repoUrl = 'https://github.com/BackplaneWorks/Backplane'
$pins = @{   # scripts\winvm\release-runner-setup.ps1 pins the same
  ninja   = @{ v = '1.13.2'; sha = '07fc8261b42b20e71d1720b39068c2e14ffcee6396b76fb7a795fb460b78dc65' }
  runner  = @{ v = '2.338.2'; sha = 'a1f17aa987fc8158bc7521d284912267a0d01b7c2c4684b33c86783b5e8221cc' }
  rustup  = @{ sha = '0dc87b5146cae6cc2f7dd73ba0c44d5937cdbb50b3937d6a5bb3b9a8f303876b' }
  sccache = @{ v = '0.19.0'; sha = '130e4f8eb672e76590e9993c2ab890c4763b88238577bb11d8062158c7698353' }
}
if (-not $Name) { $Name = ("$([Environment]::MachineName)".ToLower() -replace '[^a-z0-9._-]', '-') + '-ci' }
if ($Name -notmatch '^[A-Za-z0-9._-]+$' -or $User -notmatch '^[A-Za-z0-9._-]+$') { throw 'setup-windows: -Name and -User take letters, digits, . _ -' }
if ($CpuPct -lt 10 -or $CpuPct -gt 100) { throw 'setup-windows: -CpuPct takes 10 to 100' }
if ($TokenFile -and -not ((Test-Path -LiteralPath $TokenFile) -and (Get-Item -LiteralPath $TokenFile).Length -gt 0)) { throw "setup-windows: -TokenFile $TokenFile is missing or empty" }
$onWindows = [Environment]::OSVersion.Platform -eq [PlatformID]::Win32NT
if ($Apply -and -not $onWindows) { throw 'setup-windows: -Apply runs on Windows; without it, this is a dry run anywhere' }
$runner = "$Root\runner"; $hooks = "$Root\hooks"; $tools = "$Root\tools"; $cache = "$Root\cache"   # plain strings: this also runs where there is no C:
$svc = "actions.runner.BackplaneWorks-Backplane.$Name"
$task = "Backplane CI runner $Name"
$jobs = [Math]::Max(2, [int][Math]::Floor([Environment]::ProcessorCount * $CpuPct / 100))

# say what would be done, or do it
function Step([string]$what, [scriptblock]$do) { if ($Apply) { & $do } else { Write-Output "would: $what" } }

if ($Apply -and (Get-CimInstance Win32_Process -Filter "Name='Runner.Worker.exe'" | Where-Object { "$($_.ExecutablePath)" -like "$runner\*" })) {
  throw 'setup-windows: a job is running on this runner: starting it again would end the job. Run this when it is done'
}
if ($Status) {
  if ($onWindows) { Get-Service -Name $svc -ErrorAction SilentlyContinue | Format-List Name, Status, StartType; Get-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue | Format-List TaskName, State }
  if (Test-Path -LiteralPath "$runner\.runner") { Write-Output "registered: $runner" } else { Write-Output 'not registered' }
  if ($onWindows) { Get-PSDrive -Name $Root.Substring(0, 1) | Format-List Name, Free }
  exit 0
}
if ($Uninstall) {
  Step "stop and delete the service $svc, or the task and the automatic sign-in of -Desktop" {
    Stop-Service -Name $svc -ErrorAction SilentlyContinue; & sc.exe delete $svc | Out-Null
    if (Get-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue) {
      Stop-ScheduledTask -TaskName $task; Unregister-ScheduledTask -TaskName $task -Confirm:$false
      Set-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon' -Name AutoAdminLogon -Value '0'
    }
  }
  if ($TokenFile) {
    Step "unregister the runner and remove $TokenFile" {
      Push-Location $runner; try { & .\config.cmd remove --token (Get-Content -Raw -LiteralPath $TokenFile).Trim() } finally { Pop-Location }
      Remove-Item -LiteralPath $TokenFile -Force
    }
  }
  Write-Output "setup-windows: removed the service; the account $User and $Root are left for you to delete"
  exit 0
}

# ---- every file that gets installed, staged first
if (-not $Stage) { $Stage = Join-Path ([IO.Path]::GetTempPath()) ("bp-ci-stage-" + [Guid]::NewGuid().ToString('N').Substring(0, 8)) }
$stageHooks = [IO.Path]::Combine($Stage, 'hooks')
New-Item -ItemType Directory -Force $stageHooks | Out-Null
Copy-Item -Force ([IO.Path]::Combine((Split-Path -Parent $PSScriptRoot), 'runner-guard.ps1')) ([IO.Path]::Combine($stageHooks, 'runner-guard.ps1'))
Copy-Item -Force ([IO.Path]::Combine($PSScriptRoot, 'job-completed.ps1')) ([IO.Path]::Combine($stageHooks, 'job-completed.ps1'))
$hookFiles = @('runner-guard.ps1', 'job-completed.ps1', 'runner-guard.roles')
if ($Desktop) { $hookFiles += 'run-in-session.ps1'; Copy-Item -Force ([IO.Path]::Combine($PSScriptRoot, 'run-in-session.ps1')) ([IO.Path]::Combine($stageHooks, 'run-in-session.ps1')) }
Set-Content -LiteralPath ([IO.Path]::Combine($stageHooks, 'runner-guard.roles')) -Value 'ci' -Encoding ascii
$envLines = @(
  "ACTIONS_RUNNER_HOOK_JOB_STARTED=$hooks\runner-guard.ps1"
  "ACTIONS_RUNNER_HOOK_JOB_COMPLETED=$hooks\job-completed.ps1"
  "BP_CI_CACHE=$cache"
  "CARGO_HOME=$cache\cargo"
  "RUSTUP_HOME=$cache\rustup"
  "CARGO_BUILD_JOBS=$jobs"
  "SCCACHE_DIR=$cache\sccache"
  "SCCACHE_CACHE_SIZE=30G"
)
Set-Content -LiteralPath ([IO.Path]::Combine($Stage, 'env')) -Value $envLines -Encoding ascii
Write-Output "setup-windows: runner $Name as $User in $Root, labels self-hosted,windows,x64,$Label,$Label-main, role ci, cargo -j $jobs of $([Environment]::ProcessorCount) cores"
Write-Output "setup-windows: files staged in $Stage"

function Get-Pinned([string]$url, [string]$sha, [string]$out) {
  if ((Test-Path $out) -and ((Get-FileHash -Algorithm SHA256 $out).Hash -ieq $sha)) { return $out }
  Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $out
  $got = (Get-FileHash -Algorithm SHA256 $out).Hash
  if ($got -ine $sha) { Remove-Item $out; throw "$url : sha256 $got, pinned $sha" }
  $out
}

# ---- the machine
# the PATH as the machine has it now: a service (sshd) started before a tool was installed hands on an older one
if ($onWindows) { $env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' + $env:Path }
Step 'check for Git for Windows (bash), Python 3, Visual Studio Build Tools (C++) and a Windows SDK (fxc.exe)' {
  foreach ($c in 'git', 'bash', 'python') { if (-not (Get-Command $c -ErrorAction SilentlyContinue)) { throw "setup-windows: $c is not on PATH: install it first" } }
  $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
  if (-not (Test-Path $vswhere) -or -not (& $vswhere -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath)) {
    throw 'setup-windows: Visual Studio Build Tools with the C++ workload is not installed'
  }
  if (-not (Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\fxc.exe' -ErrorAction SilentlyContinue)) { throw 'setup-windows: no fxc.exe in any Windows SDK' }
}
Step "create $Root and its tools, cache and hooks directories" {
  New-Item -ItemType Directory -Force $Root, $runner, $hooks, $tools, "$tools\bin", "$tools\dl", $cache, "$cache\sccache", "$cache\cargo", "$cache\rustup" | Out-Null
}
$password = $null
Step "create the standard local account $User when it is not there; its password is random, set only when the service or the sign-in is (re)installed, and kept nowhere else" {
  $exists = [bool](Get-LocalUser -Name $User -ErrorAction SilentlyContinue)
  if (-not $exists -or $TokenFile -or $Desktop) {
    # a new password only with a (re)registration, which hands it to the service: an installed service keeps working when this runs again without a token
    $bytes = New-Object byte[] 32; [Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
    $script:password = 'Bp1!' + [Convert]::ToBase64String($bytes)
    $secure = ConvertTo-SecureString $script:password -AsPlainText -Force
    if ($exists) { Set-LocalUser -Name $User -Password $secure }
    else { New-LocalUser -Name $User -Password $secure -PasswordNeverExpires -UserMayNotChangePassword -Description 'Backplane CI runner (GitHub Actions)' | Out-Null }
  }
  if (Get-LocalGroupMember -Group 'Administrators' -Member $User -ErrorAction SilentlyContinue) { throw "setup-windows: $User is an administrator: the CI account must be a standard user" }
}
Step 'fetch sccache, ninja, rustup (stable, MSVC) and the runner, each by pinned sha256' {
  $env:RUSTUP_HOME = "$cache\rustup"; $env:CARGO_HOME = "$cache\cargo"
  if (-not (Test-Path "$cache\cargo\bin\rustup.exe")) {
    $ri = Get-Pinned 'https://static.rust-lang.org/rustup/archive/1.29.4/x86_64-pc-windows-msvc/rustup-init.exe' $pins.rustup.sha "$tools\dl\rustup-init.exe"
    & $ri -y --no-modify-path --profile minimal --default-toolchain stable --default-host x86_64-pc-windows-msvc
    if ($LASTEXITCODE) { throw "rustup-init failed ($LASTEXITCODE)" }
  }
  if (-not (Test-Path "$tools\bin\sccache.exe")) {
    $t = Get-Pinned "https://github.com/mozilla/sccache/releases/download/v$($pins.sccache.v)/sccache-v$($pins.sccache.v)-x86_64-pc-windows-msvc.tar.gz" $pins.sccache.sha "$tools\dl\sccache.tgz"
    tar -xzf $t -C "$tools\dl"
    Copy-Item -Force "$tools\dl\sccache-v$($pins.sccache.v)-x86_64-pc-windows-msvc\sccache.exe" "$tools\bin\sccache.exe"
  }
  if (-not (Test-Path "$tools\bin\ninja.exe")) {   # the cef crate's wrapper is built with CMake and Ninja
    $n = Get-Pinned "https://github.com/ninja-build/ninja/releases/download/v$($pins.ninja.v)/ninja-win.zip" $pins.ninja.sha "$tools\dl\ninja.zip"
    Expand-Archive -Force $n "$tools\bin"
  }
  if (-not (Test-Path "$runner\config.cmd")) {
    $z = Get-Pinned "https://github.com/actions/runner/releases/download/v$($pins.runner.v)/actions-runner-win-x64-$($pins.runner.v).zip" $pins.runner.sha "$tools\dl\runner.zip"
    Expand-Archive -Force $z $runner
  }
}
Step "install the hooks and the runner's .env, and close them to $User (read and run only)" {
  if (Test-Path "$hooks\*") { & icacls.exe "$hooks\*" /reset /Q | Out-Null }   # files an earlier version of this script closed to everybody
  Copy-Item -Force "$stageHooks\*" $hooks
  $path = "PATH=$cache\cargo\bin;$tools\bin;$env:ProgramFiles\Git\bin;$env:ProgramFiles\Git\usr\bin;$([Environment]::GetEnvironmentVariable('Path', 'Machine'))"
  Set-Content -LiteralPath "$runner\.env" -Value ($envLines + $path) -Encoding ascii
  # modify on the root, inherited by what is below it; the hooks and .env take no inheritance and give the account read (and run) alone
  & icacls.exe $Root /grant "${User}:(OI)(CI)M" /Q | Out-Null
  # (the directory alone, and its files inherit from it: an (OI)(CI) grant on a file itself leaves that file with no access entry at all)
  & icacls.exe $hooks /inheritance:r /grant:r 'Administrators:(OI)(CI)F' 'SYSTEM:(OI)(CI)F' "${User}:(OI)(CI)RX" /Q | Out-Null
  & icacls.exe "$hooks\*" /reset /Q | Out-Null
  foreach ($f in $hookFiles) {
    $mine = @((Get-Acl "$hooks\$f").Access | Where-Object { "$($_.IdentityReference)" -like "*\$User" })
    if ($mine.Count -ne 1 -or "$($mine[0].FileSystemRights)" -ne 'ReadAndExecute, Synchronize') { throw "setup-windows: $hooks\$f must be readable, and no more, by ${User}: $($mine.FileSystemRights)" }
  }
  # the account may not replace .env (which names the guard): no write or delete on the file, no delete-child on its directory
  & icacls.exe "$runner\.env" /inheritance:r /grant:r 'Administrators:F' 'SYSTEM:F' "${User}:R" /Q | Out-Null
  & icacls.exe $runner /deny "${User}:(DC)" /Q | Out-Null
}
Step "let $User make symbolic links (setup-bun and the tests make them; an ordinary account may not)" {
  # the right itself and nothing else, added by the system's own call (LsaAddAccountRights leaves everybody else's rights as they are). It counts from the
  # account's next sign-in: the service is started again below
  Add-Type -TypeDefinition @'
using System; using System.ComponentModel; using System.Runtime.InteropServices; using System.Security.Principal;
public static class BpLsa {
  [StructLayout(LayoutKind.Sequential)] struct Attr { public int Length; public IntPtr Root, Name; public int Attributes; public IntPtr Sd, Qos; }
  [StructLayout(LayoutKind.Sequential)] struct Str { public ushort Length, Max; public IntPtr Buffer; }
  [DllImport("advapi32.dll")] static extern uint LsaOpenPolicy(IntPtr system, ref Attr attr, int access, out IntPtr policy);
  [DllImport("advapi32.dll")] static extern uint LsaAddAccountRights(IntPtr policy, byte[] sid, Str[] rights, int count);
  [DllImport("advapi32.dll")] static extern int LsaNtStatusToWinError(uint status);
  [DllImport("advapi32.dll")] static extern uint LsaClose(IntPtr policy);
  static void Check(uint status) { if (status != 0) throw new Win32Exception(LsaNtStatusToWinError(status)); }
  [DllImport("advapi32.dll")] static extern uint LsaStorePrivateData(IntPtr policy, ref Str key, ref Str data);
  static Str Text(string t) { return new Str { Length = (ushort)(t.Length * 2), Max = (ushort)(t.Length * 2 + 2), Buffer = Marshal.StringToHGlobalUni(t) }; }
  public static void Keep(string key, string data) {
    var attr = new Attr(); attr.Length = Marshal.SizeOf(attr); IntPtr policy; Check(LsaOpenPolicy(IntPtr.Zero, ref attr, 0x20, out policy)); var k = Text(key); var d = Text(data);
    try { Check(LsaStorePrivateData(policy, ref k, ref d)); } finally { Marshal.FreeHGlobal(k.Buffer); Marshal.ZeroFreeGlobalAllocUnicode(d.Buffer); LsaClose(policy); }
  }
  public static void Add(string account, string right) {
    var id = (SecurityIdentifier)new NTAccount(account).Translate(typeof(SecurityIdentifier)); var sid = new byte[id.BinaryLength]; id.GetBinaryForm(sid, 0);
    var attr = new Attr(); attr.Length = Marshal.SizeOf(attr); IntPtr policy; Check(LsaOpenPolicy(IntPtr.Zero, ref attr, 0x810, out policy));
    var s = new Str { Length = (ushort)(right.Length * 2), Max = (ushort)(right.Length * 2 + 2), Buffer = Marshal.StringToHGlobalUni(right) };
    try { Check(LsaAddAccountRights(policy, sid, new[] { s }, 1)); } finally { Marshal.FreeHGlobal(s.Buffer); LsaClose(policy); }
  }
}
'@
  [BpLsa]::Add($User, 'SeCreateSymbolicLinkPrivilege')
}
Step 'below-normal priority for the runner and every process it starts' {
  foreach ($exe in 'Runner.Listener.exe', 'Runner.Worker.exe') {
    $k = "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\$exe\PerfOptions"
    New-Item -Path $k -Force | Out-Null
    Set-ItemProperty -Path $k -Name CpuPriorityClass -Type DWord -Value 5   # 5: below normal; children inherit it
  }
}
if ($TokenFile) {
  Step "register the runner $Name$(if (-not $Desktop) { " as a service running as $User" }), and remove $TokenFile" {
    Push-Location $runner
    try {
      # a runner registered before is unregistered first (config.cmd refuses to configure one twice)
      if (Test-Path -LiteralPath '.runner') { & .\config.cmd remove --token (Get-Content -Raw -LiteralPath $TokenFile).Trim() }
      $as = if ($Desktop) { @() } else { @('--runasservice', '--windowslogonaccount', ".\$User", '--windowslogonpassword', $script:password) }
      & .\config.cmd --unattended --url $repoUrl --token (Get-Content -Raw -LiteralPath $TokenFile).Trim() --name $Name --labels "$Label,$Label-main" --work _work --replace @as
      if ($LASTEXITCODE) { throw "config.cmd failed ($LASTEXITCODE)" }
    } finally { Pop-Location; Remove-Item -LiteralPath $TokenFile -Force }
  }
}
if ($Desktop) {
  Step "sign $User in at boot, and start the runner in that session by the task '$task' in place of the service" {
    if (Get-Service -Name $svc -ErrorAction SilentlyContinue) { Stop-Service -Name $svc -Force; & sc.exe delete $svc | Out-Null }
    [BpLsa]::Keep('DefaultPassword', $script:password)
    $w = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon'
    Remove-ItemProperty $w -Name DefaultPassword, AutoLogonCount -ErrorAction SilentlyContinue   # never in the registry, where every account can read it
    Set-ItemProperty $w -Name AutoAdminLogon -Value '1'; Set-ItemProperty $w -Name DefaultUserName -Value $User; Set-ItemProperty $w -Name DefaultDomainName -Value $env:COMPUTERNAME
    $o = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\OOBE'; New-Item -Path $o -Force | Out-Null   # no page of questions over the desktop at the first sign-in
    Set-ItemProperty $o -Name DisablePrivacyExperience -Type DWord -Value 1
    & powercfg.exe /change monitor-timeout-ac 0; & powercfg.exe /change standby-timeout-ac 0
    # a program that listens is still blocked from outside, but no firewall question dims the desktop over the window under test
    Set-NetFirewallProfile -All -NotifyOnListen False
    $act = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$hooks\run-in-session.ps1`" -Root `"$Root`""
    $set = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1)
    Register-ScheduledTask -Force -TaskName $task -Action $act -Settings $set -Trigger (New-ScheduledTaskTrigger -AtLogOn -User "$env:COMPUTERNAME\$User") `
      -Principal (New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$User" -LogonType Interactive -RunLevel Limited) | Out-Null
    Write-Output "setup-windows: the runner starts when $User signs in, which Windows does at the next boot"
  }
}
$password = $null
if (-not $Desktop) { Step "start the service $svc when the runner is registered" {
  if (Test-Path -LiteralPath "$runner\.runner") { Restart-Service -Name $svc; Get-Service -Name $svc | Format-List Name, Status }
  else { Write-Output 'setup-windows: the runner is not registered (run again with -TokenFile): nothing was started' }
} }
if ($Apply) { Write-Output 'setup-windows: done. Then name the system in the repo variable CI_RUNNERS (docs/ci.md)' }
else { Write-Output 'setup-windows: dry run, nothing was changed. Run again with -Apply.' }

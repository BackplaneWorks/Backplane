# The tools scripts\runners\setup-windows.ps1 checks for, on a new Azure VM (docs/ci.md, "More machines when jobs wait"): Git for Windows, Python 3, Visual Studio Build
# Tools with C++, a Windows SDK and lld-link. Run as an administrator by scripts/ci-azure/vm.sh, through Azure's run command. Safe to run again.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$dl = 'C:\bp-setup'; New-Item -ItemType Directory -Force $dl | Out-Null
function Get-Pinned([string]$url, [string]$sha, [string]$out) {
  Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $out
  $got = (Get-FileHash -Algorithm SHA256 $out).Hash
  if ($got -ine $sha) { Remove-Item $out; throw "$url : sha256 $got, pinned $sha" }
}
function Run([string]$exe, [string[]]$more, [int[]]$good = @(0)) {
  $p = Start-Process $exe -ArgumentList $more -Wait -PassThru
  if ($good -notcontains $p.ExitCode) { throw "$exe ended with $($p.ExitCode)" }
}
if (-not (Test-Path 'C:\Program Files\Git\cmd\git.exe')) {
  Get-Pinned 'https://github.com/git-for-windows/git/releases/download/v2.56.1.windows.2/Git-2.56.1.2-64-bit.exe' '4666c08263a3d9e2b2631cc27a4b4b4fac67ce9815470b8fe10219dc09bd8b1f' "$dl\git.exe"
  Run "$dl\git.exe" '/VERYSILENT', '/NORESTART', '/NOCANCEL', '/SP-', '/o:PathOption=Cmd'
}
if (-not (Test-Path 'C:\Python313\python.exe')) {
  # no pinned hash: python.org's own signature is checked instead
  Invoke-WebRequest -UseBasicParsing -Uri 'https://www.python.org/ftp/python/3.13.1/python-3.13.1-amd64.exe' -OutFile "$dl\python.exe"
  $s = Get-AuthenticodeSignature "$dl\python.exe"
  if ($s.Status -ne 'Valid' -or $s.SignerCertificate.Subject -notmatch 'Python Software Foundation') { throw 'python: not signed by the Python Software Foundation' }
  Run "$dl\python.exe" '/quiet', 'InstallAllUsers=1', 'PrependPath=1', 'TargetDir=C:\Python313', 'Include_launcher=0', 'Include_test=0'
}
# the hub and its tests start it as `python3`, and as `py -3`
if (-not (Test-Path 'C:\Python313\python3.exe')) { Copy-Item 'C:\Python313\python.exe' 'C:\Python313\python3.exe' }
if (-not (Test-Path 'C:\Windows\py.exe')) {
  Invoke-WebRequest -UseBasicParsing -Uri 'https://www.python.org/ftp/python/3.13.1/win32/launcher.msi' -OutFile "$dl\py.msi"
  $s = Get-AuthenticodeSignature "$dl\py.msi"
  if ($s.Status -ne 'Valid' -or $s.SignerCertificate.Subject -notmatch 'Python Software Foundation') { throw 'py: not signed by the Python Software Foundation' }
  Run 'msiexec.exe' '/i', "$dl\py.msi", '/qn', '/norestart', 'ALLUSERS=1'
}
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
if (-not (Test-Path $vswhere) -or -not (& $vswhere -products * -requires Microsoft.VisualStudio.Component.VC.Llvm.Clang -property installationPath)) {
  Invoke-WebRequest -UseBasicParsing -Uri 'https://aka.ms/vs/17/release/vs_BuildTools.exe' -OutFile "$dl\vs.exe"
  $s = Get-AuthenticodeSignature "$dl\vs.exe"
  if ($s.Status -ne 'Valid' -or $s.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation') { throw 'Build Tools: not signed by Microsoft' }
  Run "$dl\vs.exe" @('--quiet', '--wait', '--norestart', '--nocache', '--add', 'Microsoft.VisualStudio.Workload.VCTools', '--includeRecommended', '--add', 'Microsoft.VisualStudio.Component.VC.Llvm.Clang') @(0, 3010)
}
# what a job would otherwise fetch or miss: PowerShell 7 (install-action's own shell), cargo-nextest, and the Build Tools' CMake
$tools = 'C:\bp-tools'; New-Item -ItemType Directory -Force "$tools\pwsh", "$tools\bin" | Out-Null
if (-not (Test-Path "$tools\pwsh\pwsh.exe")) {
  Get-Pinned 'https://github.com/PowerShell/PowerShell/releases/download/v7.7.1/PowerShell-7.7.1-win-x64.zip' '8f4c3878c8da9a5a599c23294fd585ab3c4269a4ec140cf18b7904cdca132a48' "$dl\pwsh.zip"
  Expand-Archive -Force "$dl\pwsh.zip" "$tools\pwsh"
}
if (-not (Test-Path "$tools\bin\cargo-nextest.exe")) {
  Get-Pinned 'https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-0.9.155/cargo-nextest-0.9.155-x86_64-pc-windows-msvc.zip' 'ac1108241aad54000b9fd7b9617cbfc04e4c124b38dd67f56c911c4c4d672cdd' "$dl\nextest.zip"
  Expand-Archive -Force "$dl\nextest.zip" "$tools\bin"
}
$cmake = (Get-ChildItem "${env:ProgramFiles(x86)}\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin" -ErrorAction SilentlyContinue | Select-Object -First 1).DirectoryName
foreach ($d in "$tools\pwsh", "$tools\bin", $cmake) {
  $path = [Environment]::GetEnvironmentVariable('Path', 'Machine')
  if ($d -and $path -notlike "*$d*") { [Environment]::SetEnvironmentVariable('Path', "$path;$d", 'Machine') }
}
# bash for the workflows' `shell: bash`, before System32's own (WSL's)
$path = [Environment]::GetEnvironmentVariable('Path', 'Machine')
if ($path -notlike '*C:\Program Files\Git\bin*') { [Environment]::SetEnvironmentVariable('Path', "C:\Program Files\Git\bin;$path", 'Machine') }
$env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine')
git config --system core.longpaths true
Set-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\FileSystem' -Name LongPathsEnabled -Value 1
# a build writes tens of thousands of files: the scanner looks at everything but the CI directory
Add-MpPreference -ExclusionPath 'C:\bp-ci' -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force $dl
"bootstrap: $(git --version), $(python3 --version), $(py -3 --version), $(& $vswhere -products * -property installationVersion), $((Get-PSDrive C).Free / 1GB -as [int]) GB free"
'bp-ok'

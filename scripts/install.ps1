# Installs mush on Windows, and puts it in the PATH. With an invite, it also adds this computer to a mesh. Run it in PowerShell as administrator:
#
#   & ([scriptblock]::Create((irm https://github.com/nquandt/mush/releases/latest/download/install.ps1))) [<invite>] [-Lite] [-Name NAME] [-User USER]
#
# -Lite installs mush-lite: no portal, no private names and no mailbox.
# Without an invite, the script installs only the program. Use this on a computer of the owner.
param(
    [Parameter(Position = 0)][string]$Invite,
    [string]$Name,
    [string]$User,
    [switch]$Lite
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$url = if ($env:MUSH_URL) { $env:MUSH_URL } else { 'https://github.com/nquandt/mush/releases' }
# GitHub keeps each version under the tag v<version>. Other sites use <url>/<version>/<file>.
$github = $url.StartsWith('https://github.com/')
function At([string]$v, [string]$f) {
    if ($github) { if ($v -eq 'latest') { "$url/latest/download/latest" } else { "$url/download/v$v/$f" } }
    else { if ($v -eq 'latest') { "$url/latest" } else { "$url/$v/$f" } }
}

$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) { throw 'Start PowerShell as administrator, then run the command again.' }

$arch = switch ($env:PROCESSOR_ARCHITECTURE) {
    'AMD64' { 'x86_64' }
    'ARM64' { 'aarch64' }
    default { throw "This CPU is not supported: $env:PROCESSOR_ARCHITECTURE" }
}
$file = if ($Lite) { "mush-lite-windows-$arch.exe" } else { "mush-windows-$arch.exe" }
$version = ([string](Invoke-RestMethod (At 'latest' ''))).Trim()
Write-Host "mush $version for windows $arch"

$dir = Join-Path $env:TEMP ("mush-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $dir | Out-Null
try {
    $exe = Join-Path $dir 'mush.exe'
    Invoke-WebRequest -UseBasicParsing (At $version $file) -OutFile $exe
    $sums = (Invoke-WebRequest -UseBasicParsing (At $version 'SHA256SUMS')).Content
    if ($sums -is [byte[]]) { $sums = [Text.Encoding]::UTF8.GetString($sums) }
    $want = ($sums -split "`n" | Where-Object { $_ -match "^\s*([0-9a-f]{64})\s+\*?$([regex]::Escape($file))\s*$" } |
        ForEach-Object { $Matches[1] } | Select-Object -First 1)
    $have = (Get-FileHash -Algorithm SHA256 $exe).Hash.ToLower()
    if (-not $want -or $want -ne $have) { throw 'The download is damaged.' }

    $arguments = @('install')
    if ($Invite) { $arguments += $Invite }
    if ($Name) { $arguments += @('--name', $Name) }
    if ($User) { $arguments += @('--user', $User) }
    & $exe @arguments
    if ($LASTEXITCODE -ne 0) { throw "mush install stopped with code $LASTEXITCODE." }
    # New terminals read the PATH from Windows. This terminal needs the change too.
    $folder = Join-Path $env:ProgramFiles 'mush'
    if (($env:Path -split ';') -notcontains $folder) { $env:Path += ";$folder" }
}
finally {
    Remove-Item -LiteralPath (Join-Path $dir 'mush.exe') -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $dir -ErrorAction SilentlyContinue
}

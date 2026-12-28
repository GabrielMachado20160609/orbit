# Tests the installer on a clean Windows (`Build Windows` job in ci.yml): installs, opens,
# updates with the same script the updater uses, uninstalls and checks what is left.
#
#   pwsh packaging/windows/test-installer.ps1 -Setup <setup.exe> -NewSetup <newer setup> `
#     -Version 0.82.0 -NewVersion 9999.0.0
#
# Changes the registry and the current user's %LOCALAPPDATA%: run it on a disposable machine.
param(
    [Parameter(Mandatory)] [string] $Setup,
    [Parameter(Mandatory)] [string] $NewSetup,
    [Parameter(Mandatory)] [string] $Version,
    [Parameter(Mandatory)] [string] $NewVersion
)
$ErrorActionPreference = 'Stop'

$root = (Resolve-Path "$PSScriptRoot/../..").Path
$id = [regex]::Match((Get-Content "$PSScriptRoot/orbit.iss" -Raw), 'AppId=\{(\{[0-9A-F-]+\})').Groups[1].Value
$arp = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\${id}_is1"
$url = 'HKCU:\Software\Classes\orbit'
$menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'Orbit.lnk'
$settings = Join-Path $env:APPDATA 'Orbit\ci-user-config.txt'
$silent = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'

function Check([bool] $ok, [string] $what) {
    if (-not $ok) { throw "FAILED: $what" }
    Write-Host "ok  $what"
}
function Wait-For([scriptblock] $condition, [int] $seconds, [string] $what) {
    $end = (Get-Date).AddSeconds($seconds)
    while (-not (& $condition) -and (Get-Date) -lt $end) { Start-Sleep -Milliseconds 300 }
    Check ([bool](& $condition)) $what
}
function Run([string] $exe, [string[]] $arguments) {
    (Start-Process $exe -ArgumentList $arguments -Wait -PassThru).ExitCode
}
function Get-Orbit([string] $dir) {
    Get-Process orbit -ErrorAction Ignore | Where-Object { $_.Path -eq "$dir\orbit.exe" }
}
# Runs an updater script with the same command line as spawn_detached
# (apps/orbit/src/update_install.rs).
function Start-Updater([string] $source, [string] $exe, [string] $download) {
    $script = Join-Path $env:TEMP 'orbit-update.cmd'
    $body = (Get-Content "$root/apps/orbit/src/$source" -Raw) -replace "`r`n", "`n" -replace "`n", "`r`n"
    [IO.File]::WriteAllText($script, $body, [Text.Encoding]::ASCII)
    $info = [Diagnostics.ProcessStartInfo]::new($env:ComSpec)
    $info.Arguments = "/d /s /c `"`"$script`" `"$exe`" `"$download`"`""
    $info.CreateNoWindow = $true
    [Diagnostics.Process]::Start($info) | Out-Null
}
function Set-UrlCommand([string] $exe) {
    New-Item "$url\shell\open\command" -Force | Out-Null
    Set-Item "$url\shell\open\command" "`"$exe`" `"%1`""
}
function Get-UrlCommand { (Get-Item "$url\shell\open\command" -ErrorAction Ignore)?.GetValue('') }

New-Item (Split-Path $settings) -ItemType Directory -Force | Out-Null
Set-Content $settings 'settings'

Write-Host '--- default folder, without administrator'
$default = Join-Path $env:LOCALAPPDATA 'Programs\Orbit'
Check ((Run $Setup $silent) -eq 0) 'installs silently'
Check (Test-Path "$default\orbit.exe") "installs into $default"
# The runner already has the Visual C++ runtime, so opening here does not prove it is not needed.
$bytes = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes("$default\orbit.exe"))
Check (-not $bytes.Contains('VCRUNTIME140')) 'orbit.exe does not depend on the Visual C++ Redistributable'
Check (Test-Path $menu) 'creates the Start menu shortcut'
Check ((Get-ItemProperty $arp).DisplayVersion -eq $Version) "Installed apps shows $Version"
Check (-not (Test-Path $url)) 'does not register orbit:// on its own'
Check ((Run "$default\unins000.exe" $silent) -eq 0) 'uninstalls'
Wait-For { -not (Test-Path $default) } 20 'does not leave the program folder'

Write-Host '--- folder with an accent and &, with orbit:// registered earlier by the portable copy'
$dir = Join-Path $env:LOCALAPPDATA 'Programs\João & Orbit'
Set-UrlCommand 'C:\Downloads\orbit-windows-x86_64.exe'
Check ((Run $Setup ($silent + "`"/DIR=$dir`"")) -eq 0) 'installs into the chosen folder'
Check ((Get-UrlCommand) -eq "`"$dir\orbit.exe`" `"%1`"") 'orbit:// now opens the installed copy'

Write-Host '--- opens and updates with the updater script'
$env:ORBIT_NO_UPDATE_CHECK = '1'
$app = Start-Process "$dir\orbit.exe" -PassThru
Start-Sleep 5
Check (-not $app.HasExited) 'the installed Orbit opens and stays open'
Check ((Run "$dir\unins000.exe" $silent) -ne 0) 'refuses to uninstall while Orbit is open'
Check (Test-Path "$dir\orbit.exe") 'and deletes nothing'

$download = Join-Path $env:TEMP 'orbit-update-João & new.exe'
Copy-Item $NewSetup $download -Force
Start-Updater 'update_setup.cmd' "$dir\orbit.exe" $download
Start-Sleep 3
Check ((Get-ItemProperty $arp).DisplayVersion -eq $Version) 'waits for Orbit to close before replacing'
$app.Kill()
Wait-For { (Get-ItemProperty $arp).DisplayVersion -eq $NewVersion } 60 "Installed apps now shows $NewVersion"
Wait-For { Get-Orbit $dir } 30 'reopens Orbit after updating'
Wait-For { -not (Test-Path $download) } 20 'deletes the downloaded installer'
Check (@(Get-ChildItem $dir -Filter 'unins*.exe').Count -eq 1) 'still has a single uninstaller'
Check ((Get-ItemProperty $arp).InstallLocation.TrimEnd('\') -eq $dir) 'stays in the same folder'

Write-Host '--- uninstalls'
Get-Orbit $dir | Stop-Process -Force
Start-Sleep 1
Check ((Run "$dir\unins000.exe" $silent) -eq 0) 'uninstalls after updating'
Wait-For { -not (Test-Path "$dir\orbit.exe") } 20 'removes the executable'
Check (-not (Test-Path $arp)) 'is removed from Installed apps'
Check (-not (Test-Path $menu)) 'removes the shortcut'
Check (-not (Test-Path $url)) 'removes the orbit:// that pointed to it'
Check (Test-Path $settings) 'keeps the settings in %APPDATA%\Orbit'

Write-Host '--- orbit:// of another copy is kept'
Check ((Run $Setup $silent) -eq 0) 'installs again'
Set-UrlCommand 'C:\Other\orbit.exe'
Check ((Run "$default\unins000.exe" $silent) -eq 0) 'uninstalls'
Check ((Get-UrlCommand) -eq '"C:\Other\orbit.exe" "%1"') 'does not touch the orbit:// of another copy'

Write-Host '--- updates the portable copy in a folder with an accent and &'
$portable = Join-Path $env:TEMP 'João & portable'
New-Item $portable -ItemType Directory -Force | Out-Null
Copy-Item "$root/target/release/orbit.exe" "$portable\orbit.exe" -Force
$download = Join-Path $env:TEMP 'orbit-update-João & portable.exe'
# The same executable with one extra byte plays the role of the new version.
Copy-Item "$portable\orbit.exe" $download -Force
$stream = [IO.File]::Open($download, 'Append')
$stream.WriteByte(0)
$stream.Close()
$oldSize = (Get-Item "$portable\orbit.exe").Length
$app = Start-Process "$portable\orbit.exe" -PassThru
Start-Sleep 5
Check (-not $app.HasExited) 'the portable Orbit opens and stays open'
Start-Updater 'update_portable.cmd' "$portable\orbit.exe" $download
Start-Sleep 3
Check ((Get-Item "$portable\orbit.exe").Length -eq $oldSize) 'waits for Orbit to close before replacing'
$app.Kill()
Wait-For { (Get-Item "$portable\orbit.exe" -ErrorAction Ignore).Length -eq $oldSize + 1 } 60 'replaces the executable'
Wait-For { Get-Orbit $portable } 30 'reopens Orbit after updating'
Wait-For { -not (Test-Path $download) } 20 'deletes the downloaded file'
Check (-not (Test-Path "$portable\orbit.exe.old")) 'does not leave the old executable'
Get-Orbit $portable | Stop-Process -Force

Remove-Item $url -Recurse -Force
Remove-Item $settings -Force
Write-Host 'Installer ok'

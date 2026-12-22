# Testa o instalador num Windows limpo (job `Build Windows` do ci.yml): instala, abre,
# atualiza pelo mesmo script do atualizador, desinstala e confere o que ficou.
#
#   pwsh packaging/windows/test-installer.ps1 -Setup <setup.exe> -NewSetup <setup mais novo> `
#     -Version 0.82.0 -NewVersion 9999.0.0
#
# Mexe no registro e em %LOCALAPPDATA% do usuario atual: rode numa maquina descartavel.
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
$settings = Join-Path $env:APPDATA 'Orbit\ci-config-do-usuario.txt'
$silent = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'

function Check([bool] $ok, [string] $what) {
    if (-not $ok) { throw "FALHOU: $what" }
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
function Set-UrlCommand([string] $exe) {
    New-Item "$url\shell\open\command" -Force | Out-Null
    Set-Item "$url\shell\open\command" "`"$exe`" `"%1`""
}
function Get-UrlCommand { (Get-Item "$url\shell\open\command" -ErrorAction Ignore)?.GetValue('') }

New-Item (Split-Path $settings) -ItemType Directory -Force | Out-Null
Set-Content $settings 'configuracao'

Write-Host '--- pasta padrao, sem administrador'
$default = Join-Path $env:LOCALAPPDATA 'Programs\Orbit'
Check ((Run $Setup $silent) -eq 0) 'instala em silencio'
Check (Test-Path "$default\orbit.exe") "instala em $default"
# O runner ja tem o runtime do Visual C++, entao abrir aqui nao prova que ele e dispensavel.
$bytes = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes("$default\orbit.exe"))
Check (-not $bytes.Contains('VCRUNTIME140')) 'o orbit.exe nao depende do Visual C++ Redistributable'
Check (Test-Path $menu) 'cria o atalho do menu Iniciar'
Check ((Get-ItemProperty $arp).DisplayVersion -eq $Version) "Aplicativos instalados mostra $Version"
Check (-not (Test-Path $url)) 'nao liga orbit:// por conta propria'
Check ((Run "$default\unins000.exe" $silent) -eq 0) 'desinstala'
Wait-For { -not (Test-Path $default) } 20 'nao deixa a pasta do programa'

Write-Host '--- pasta com acento e &, com orbit:// ligado antes pelo portatil'
$dir = Join-Path $env:LOCALAPPDATA 'Programs\João & Orbit'
Set-UrlCommand 'C:\Downloads\orbit-windows-x86_64.exe'
Check ((Run $Setup ($silent + "`"/DIR=$dir`"")) -eq 0) 'instala na pasta escolhida'
Check ((Get-UrlCommand) -eq "`"$dir\orbit.exe`" `"%1`"") 'orbit:// passa a abrir a copia instalada'

Write-Host '--- abre e atualiza pelo script do atualizador'
$env:ORBIT_NO_UPDATE_CHECK = '1'
$app = Start-Process "$dir\orbit.exe" -PassThru
Start-Sleep 5
Check (-not $app.HasExited) 'o Orbit instalado abre e continua aberto'
Check ((Run "$dir\unins000.exe" $silent) -ne 0) 'recusa desinstalar com o Orbit aberto'
Check (Test-Path "$dir\orbit.exe") 'e nao apaga nada'

$script = Join-Path $env:TEMP 'orbit-update.cmd'
$body = (Get-Content "$root/apps/orbit/src/update_setup.cmd" -Raw) -replace "`r`n", "`n" -replace "`n", "`r`n"
[IO.File]::WriteAllText($script, $body, [Text.Encoding]::ASCII)
$download = Join-Path $env:TEMP 'orbit-update-João & novo.exe'
Copy-Item $NewSetup $download -Force
# Mesma linha de comando montada por spawn_detached (update_install.rs).
$info = [Diagnostics.ProcessStartInfo]::new($env:ComSpec)
$info.Arguments = "/d /s /c `"`"$script`" `"$dir\orbit.exe`" `"$download`"`""
$info.CreateNoWindow = $true
[Diagnostics.Process]::Start($info) | Out-Null
Start-Sleep 3
Check ((Get-ItemProperty $arp).DisplayVersion -eq $Version) 'espera o Orbit fechar antes de trocar'
$app.Kill()
Wait-For { (Get-ItemProperty $arp).DisplayVersion -eq $NewVersion } 60 "Aplicativos instalados passa a mostrar $NewVersion"
Wait-For { Get-Orbit $dir } 30 'reabre o Orbit depois de atualizar'
Wait-For { -not (Test-Path $download) } 20 'apaga o instalador baixado'
Check (@(Get-ChildItem $dir -Filter 'unins*.exe').Count -eq 1) 'continua com um desinstalador so'
Check ((Get-ItemProperty $arp).InstallLocation.TrimEnd('\') -eq $dir) 'continua na mesma pasta'

Write-Host '--- desinstala'
Get-Orbit $dir | Stop-Process -Force
Start-Sleep 1
Check ((Run "$dir\unins000.exe" $silent) -eq 0) 'desinstala depois de atualizar'
Wait-For { -not (Test-Path "$dir\orbit.exe") } 20 'remove o executavel'
Check (-not (Test-Path $arp)) 'sai de Aplicativos instalados'
Check (-not (Test-Path $menu)) 'remove o atalho'
Check (-not (Test-Path $url)) 'remove o orbit:// que apontava para ele'
Check (Test-Path $settings) 'mantem as configuracoes em %APPDATA%\Orbit'

Write-Host '--- orbit:// de outra copia fica'
Check ((Run $Setup $silent) -eq 0) 'instala de novo'
Set-UrlCommand 'C:\Outro\orbit.exe'
Check ((Run "$default\unins000.exe" $silent) -eq 0) 'desinstala'
Check ((Get-UrlCommand) -eq '"C:\Outro\orbit.exe" "%1"') 'nao mexe no orbit:// de outra copia'

Remove-Item $url -Recurse -Force
Remove-Item $settings -Force
Write-Host 'Instalador ok'

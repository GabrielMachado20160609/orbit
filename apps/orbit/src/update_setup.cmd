@echo off
rem Atualiza um Orbit instalado pelo setup: espera o app fechar, roda o instalador novo
rem em silencio e reabre o app. Embutido por update_install.rs e testado no CI por
rem packaging/windows/test-installer.ps1.
rem   1o argumento: orbit.exe instalado; 2o: instalador baixado e ja verificado
rem Os caminhos chegam como argumentos, e nao escritos aqui, para funcionar com acentos.
set /a orbit_tries=0
:wait
set /a orbit_tries+=1
if %orbit_tries% gtr 60 goto failwait
2>nul (>>"%~1" (call )) || (ping -n 2 127.0.0.1 >nul & goto wait)
start "" /wait "%~2" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOCLOSEAPPLICATIONS /UPDATE=1 "/LOG=%TEMP%\orbit-setup.log"
if errorlevel 1 goto failsetup
goto reopen
:failwait
echo %date% %time% timeout aguardando o Orbit fechar >> "%TEMP%\orbit-update.log"
goto reopen
:failsetup
echo %date% %time% instalador terminou com erro %errorlevel%, veja orbit-setup.log >> "%TEMP%\orbit-update.log"
:reopen
set "orbit_tries="
start "" "%~1"
del /f /q "%~2" >nul 2>nul
(goto) 2>nul & del "%~f0"

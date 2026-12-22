# Instalador do Orbit para Windows

`orbit.iss` gera o `orbit-windows-x86_64-setup.exe` com o [Inno Setup](https://jrsoftware.org/isinfo.php). Ele já vem na imagem Windows do GitHub Actions, gera um arquivo só, instala sem administrador, tem português e inglês e aceita atualização em silêncio.

Cada release publica dois arquivos para Windows:

| Arquivo | Para quem | Como se atualiza |
| --- | --- | --- |
| `orbit-windows-x86_64-setup.exe` | instalação normal | baixa o instalador da versão nova e o roda em silêncio |
| `orbit-windows-x86_64.exe` | portátil | troca o próprio executável |

O nome `orbit-windows-x86_64.exe` não pode mudar: é ele que as versões já instaladas e o winget procuram na release.

## O que o instalador faz

- Instala só para o usuário atual, em `%LOCALAPPDATA%\Programs\Orbit`, sem pedir administrador. A pasta pode ser trocada.
- Cria o atalho no menu Iniciar e, se a pessoa marcar, na área de trabalho.
- Aparece em Configurações > Aplicativos instalados, com a versão certa depois de cada atualização.
- Usa as mesmas configurações do portátil (`%APPDATA%\Orbit`).
- Se os endereços `orbit://` já estavam ligados no app, eles passam a abrir a cópia instalada. Se não estavam, continuam desligados.

## O que a desinstalação faz

- Pede para fechar o Orbit, se estiver aberto.
- Remove o programa, os atalhos e o registro `orbit://`, se ele apontar para esta cópia.
- Deixa as configurações em `%APPDATA%\Orbit` e os dados do navegador integrado em `orbit.exe.WebView2`, na pasta do programa. Para apagar tudo, remova as duas pastas.

## Como o app sabe que foi instalado

`installed_by_setup` (`apps/orbit/src/update_install.rs`) compara a pasta do executável com a que o instalador gravou no registro. Por isso o `AppId` do `orbit.iss` nunca pode mudar; um teste confere se os dois lados batem. A atualização confere o SHA-256 e a assinatura GPG da release antes de rodar o instalador, como já fazia com o portátil.

## Gerar e testar

```powershell
cargo build --release --package orbit
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /DAppVersion=0.82.0 packaging\windows\orbit.iss
# target\installer\orbit-windows-x86_64-setup.exe
```

O job `Build Windows` do `ci.yml` gera o instalador em cada PR e roda `test-installer.ps1`: instala, abre, atualiza, desinstala e confere o que ficou.

## Assinatura

O instalador ainda não é assinado, então o Windows mostra o mesmo aviso do executável ("O Windows protegeu o computador"). Veja [docs/CODE-SIGNING.md](../../docs/CODE-SIGNING.md).

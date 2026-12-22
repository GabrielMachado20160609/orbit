# Orbit no winget

Pacote: `cpracideli.Orbit`, tipo `portable` (o próprio `orbit-windows-x86_64.exe` da release), comando `orbit`.

A release também traz o instalador `orbit-windows-x86_64-setup.exe` ([packaging/windows](../windows/README.md)), mas o winget continua com o portátil: o endereço do arquivo não mudou e o `installers-regex` do envio automático ignora o instalador.

Depois de aceito, a instalação fica:

```powershell
winget install --id cpracideli.Orbit --exact
winget upgrade --id cpracideli.Orbit --exact
```

## Requisitos do winget-pkgs e como o Orbit cumpre

| Requisito | Situação |
| --- | --- |
| Manifesto no esquema 1.28.0 (o 1.12.0 ainda é aceito) em três arquivos: version, defaultLocale e installer | `generate.sh` gera os três no 1.28.0 |
| `InstallerUrl` no endereço de release do próprio autor, com URL única por versão (sem link "latest") | `https://github.com/cpracideli/orbit/releases/download/vX.Y.Z/orbit-windows-x86_64.exe` |
| `InstallerSha256` do arquivo publicado | calculado a partir do download |
| Instalação silenciosa, sem interação | `portable`: o winget copia o exe e cria o comando `orbit`; não há instalador |
| Tipo de instalador correto (um exe sem instalador é `portable`, não `exe`) | `InstallerType: portable` |
| Política de privacidade, exigida porque o Orbit guarda histórico, arquivos e pareamento e pode transmitir dados pelo relay (política 1.5.1) | `PRIVACY.md`, em `PrivacyUrl` |
| Licença e metadados corretos (política 1.1) | MIT, `LicenseUrl`, descrição curta e longa, até 16 tags |
| Identificador único e um PR aberto por pacote e versão | `cpracideli.Orbit`; o PR antigo (#504856) precisa ser fechado antes do novo |
| Moniker, se houver, deve apontar para um só pacote | sem `Moniker`: `orbit` já é usado por `aHash97.Orbit` e `vantoan1511.Orbit` |
| CLA da Microsoft assinado pela conta que abre o PR | já assinado pela conta `cpracideli` |
| Passar no antivírus e na instalação de teste do pipeline de validação | validado no CI deste repositório (job `Validate manifest`); o pipeline da Microsoft roda de novo no PR |
| Assinatura de código | não é exigida pelo winget |

O atualizador embutido percebe quando o Orbit roda de uma pasta do winget (`...\WinGet\Packages\...` ou `...\WinGet\Links\...`). Nesse caso ele não troca o executável, porque o winget passaria a recusar a atualização e a desinstalação seguintes (o hash deixa de bater). Em vez disso, copia `winget upgrade --id cpracideli.Orbit --exact` e avisa na barra de status.

## Primeira versão (PR manual)

O envio automático só funciona depois que uma versão estiver aceita no winget-pkgs, porque ele parte do manifesto existente.

```bash
packaging/winget/generate.sh 0.71.0 winget-out
# winget-out/manifests/c/cpracideli/Orbit/0.71.0/ tem os três arquivos
```

Copie a pasta para o mesmo caminho num branch do fork `cpracideli/winget-pkgs` e abra o PR contra `microsoft/winget-pkgs:master` com o título `New package: cpracideli.Orbit version 0.71.0`. No Windows, dá para testar antes com `winget validate --manifest <pasta>` e, depois de `winget settings --enable LocalManifestFiles`, com `winget install --manifest <pasta>`. O job `Validate manifest` faz isso num Windows limpo a cada PR que mexe nesta pasta.

## Versões seguintes (automático)

O job `WinGet` do `ci.yml` roda depois do job `GitHub Release` em cada tag `v*` e chama `.github/workflows/winget.yml`, que usa o [WinGet Releaser](https://github.com/vedantmgoyal9/winget-releaser) (Komac) para abrir o PR da nova versão a partir do fork. Ele pula sem falhar quando:

- o segredo `WINGET_TOKEN` não existe;
- a tag é pré-release (tem `-`, como `v1.0.0-rc.1`);
- o pacote ainda não está no winget-pkgs.

Para reenviar uma versão: Actions > WinGet > Run workflow, com a tag.

O que precisa existir, uma vez só:

1. **Fork** `cpracideli/winget-pkgs` do `microsoft/winget-pkgs` (já existe).
2. **Token clássico do GitHub** com apenas o escopo `public_repo`, guardado como segredo `WINGET_TOKEN` em Settings > Secrets and variables > Actions deste repositório. Token fino (fine-grained) não serve: o Komac não consegue abrir o PR com ele. O escopo `workflow` é opcional e só evita que a sincronização do fork falhe quando a Microsoft muda arquivos de workflow; sem ele, sincronize o fork pelo botão "Sync fork" quando o envio reclamar. Dê uma validade ao token e renove quando vencer.

Os PRs automáticos passam pelo mesmo pipeline de validação, então cada versão aparece no winget depois que ele termina.

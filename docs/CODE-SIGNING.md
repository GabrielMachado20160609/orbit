# Estudo: assinatura digital do orbit.exe (SmartScreen)

Status: proposta para decisão do Caio. Nada foi alterado no CI. A implementação vem depois da escolha.

## Situação atual

- O job `Build Windows (orbit.exe)` em `.github/workflows/ci.yml` gera um `orbit.exe` sem assinatura, e o job `release` publica esse arquivo como `orbit-windows-x86_64.exe`. O mesmo job empacota esse exe no instalador `orbit-windows-x86_64-setup.exe`, também sem assinatura. Ao adotar um certificado, assine primeiro o `orbit.exe` e depois o instalador.
- O repositório é público e open source, com licença MIT (o arquivo `LICENSE` está na raiz desde o PR #19), e pertence a uma conta pessoal do GitHub (não a uma organização).
- O envio ao Winget está em `packaging/winget/`: o PR inicial é aberto à mão e as versões seguintes saem automaticamente do CI (veja `packaging/winget/README.md`). O PR antigo, microsoft/winget-pkgs #504856, foi abandonado.
- Sem assinatura, o Windows mostra "O Windows protegeu o computador" e a pessoa precisa clicar em "Executar assim mesmo". A reputação começa do zero a cada versão. No Windows 11 com Controle Inteligente de Aplicativos ligado, um executável sem assinatura e sem reputação pode ser bloqueado de vez.

## O que a assinatura resolve e o que não resolve

- Assinar não remove o aviso no primeiro dia. Segundo a documentação da Microsoft, um arquivo novo pode continuar com aviso até juntar reputação, o que leva semanas e centenas de instalações limpas. A diferença é que, com a mesma identidade assinando sempre, as versões seguintes herdam a reputação das anteriores.
- Certificado EV não pula mais o SmartScreen desde 2024. Ele se comporta como OV, então pagar mais por EV só para evitar o aviso não compensa.
- Desde junho de 2023 a chave privada de qualquer certificado OV ou EV precisa ficar em hardware (token USB ou HSM na nuvem). Para assinar no CI do GitHub, na prática a chave precisa estar num serviço de nuvem.
- Só a Microsoft Store elimina o aviso por completo, porque a loja assina o pacote MSIX com a chave da Microsoft.

## Comparação

Preços de lista consultados em dezembro de 2026, em dólar, sem impostos. Podem mudar.

| Opção | Custo por ano | Pessoa física no Brasil | Assinatura no CI | Nome mostrado como editor |
|---|---|---|---|---|
| Azure Artifact Signing (antigo Trusted Signing) | cerca de US$ 120 (US$ 9,99 por mês) | Não. Pessoa física só nos EUA e no Canadá; organizações só numa lista de países onde não encontrei o Brasil | Sim, ação oficial para GitHub Actions | Nome validado da pessoa ou empresa |
| SSL.com IV (pessoa física) com eSigner | cerca de US$ 370 (certificado US$ 129 mais eSigner a partir de US$ 20 por mês com 20 assinaturas) | Sim, validação com documento oficial; a página não cita restrição de país | Sim, eSigner tem integração oficial com CI | Nome completo da pessoa |
| DigiCert com KeyLocker | a partir de US$ 549 só o certificado OV, preço de revenda, mais KeyLocker; 1.000 assinaturas por ano incluídas | OV exige empresa | Sim | Nome da empresa |
| Certum Open Source na nuvem (SimplySign) | cerca de US$ 58 | Sim, certificado de pessoa física com o prefixo "Open Source Developer" | Não oficialmente. O acesso à chave usa código gerado no aplicativo do celular, então o normal é assinar à mão | "Open Source Developer" e o nome da pessoa |
| SignPath Foundation | grátis | Sim, para projeto open source aceito pela fundação | Sim, integração com GitHub Actions; cada versão precisa de aprovação manual no painel da SignPath | SignPath Foundation (o certificado é emitido em nome da fundação) |
| Microsoft Store (MSIX) | grátis; a conta de desenvolvedor individual não tem taxa desde setembro de 2025 | Sim | Envio pelo Partner Center; a certificação de cada atualização leva alguns dias | Microsoft assina; a loja mostra o nome da conta |
| Winget | grátis | Sim | Um PR no repositório winget-pkgs a cada versão, que dá para automatizar | Não assina nada |

## Burocracia de cada caminho

- **Azure Artifact Signing:** conta Azure com cartão, validação de identidade com documento e, para organização, número D-U-N-S, que pode levar semanas. Fora do alcance de uma pessoa física no Brasil hoje.
- **SSL.com IV:** compra, envio de documento oficial, acordos assinados e uma ligação de confirmação. A empresa fala em 3 a 5 dias. Depois disso, cadastro no eSigner e um segredo TOTP guardado como secret do GitHub.
- **DigiCert:** validação de empresa (CNPJ e verificação de endereço e telefone). Só faz sentido se o Orbit passar a ser publicado por uma empresa.
- **Certum Open Source:** compra, envio de documento pessoal e ativação do SimplySign com o aplicativo de celular. Assinar no CI exige contornar o código do celular, o que não é um uso documentado pela Certum.
- **SignPath Foundation:** pedido de adesão analisado pela fundação. As regras que li incluem: licença aprovada pela OSI sem dupla licença comercial (MIT serve); binário compilado a partir do código fonte no CI; todos os mantenedores com autenticação de dois fatores e papéis definidos (autor, revisor, aprovador); uma seção "Code signing policy" no site ou README do projeto citando a SignPath e a política de privacidade; aprovação manual de cada versão; metadados de nome e versão no executável. A fundação decide se aceita o projeto.
- **Microsoft Store:** conta individual gratuita, empacotar o Orbit como MSIX (com `runFullTrust`, porque o app abre shells e lê arquivos do usuário), página da loja com descrição e classificação etária, e certificação a cada atualização. O verificador de atualização embutido (`update_check.rs` e `update_install.rs`) precisaria ficar desligado na versão da loja, porque a loja cuida disso.
- **Winget:** manifesto YAML com URL e hash do executável do GitHub Release, enviado como PR ao winget-pkgs. O primeiro PR é manual e as versões seguintes saem do job `WinGet` do CI (`packaging/winget/README.md`). Não assina o binário. A instalação pelo winget não passa pelo navegador, mas não encontrei documentação dizendo que ela evita o SmartScreen ou o Controle Inteligente de Aplicativos, então isso precisa ser testado.

## Recomendação

1. **Pedir adesão à SignPath Foundation.** É o caminho viável agora: o projeto é open source, a licença MIT é aprovada pela OSI e já está declarada no arquivo `LICENSE`. É grátis e assina no GitHub Actions. O custo é organizacional: a seção de política de assinatura no README (que o ciclo mantém) e um clique de aprovação por versão. O editor mostrado no Windows será "SignPath Foundation", não o nome do Caio, o que também evita expor o nome completo no executável.
2. **Se a SignPath recusar ou demorar:** SSL.com IV com eSigner, por volta de US$ 370 por ano, é o caminho pago mais simples que assina sem intervenção no CI. A Certum sai mais barata, mas obriga a assinar à mão a cada versão.
3. **Em paralelo e de graça:** publicar no winget (manifesto e automação em `packaging/winget/`), e avaliar a Microsoft Store mais tarde, porque ela é a única opção que tira o aviso por completo, mas exige empacotar em MSIX e manter um build separado sem o atualizador próprio.

Azure Artifact Signing seria a melhor relação custo e esforço se o Caio passar a publicar por uma empresa num dos países atendidos, ou se a Microsoft ampliar a lista de países.

## Checklist para pedir a SignPath Foundation

- [x] Licença aprovada pela OSI, sem dupla licença comercial (MIT, arquivo `LICENSE`).
- [x] Repositório público com o código fonte completo.
- [x] Binário do Windows gerado a partir do código no GitHub Actions (job `Build Windows (orbit.exe)`).
- [ ] Autenticação de dois fatores na conta do GitHub de cada mantenedor.
- [x] Seção "Code signing policy" no README citando a SignPath Foundation, quem aprova as versões e a política de privacidade.
- [x] Nome do produto e descrição nos metadados do `orbit.exe` (já gravados pelo `apps/orbit/build.rs` com `winresource`; a versão vem do Cargo.toml).
- [ ] Enviar o formulário de adesão no site da SignPath Foundation.

## O que muda no CI depois da escolha

- SignPath: um passo depois do build do Windows envia o `orbit.exe` como artefato para a SignPath (ação `signpath/github-action-submit-signing-request`), espera a aprovação e baixa o arquivo assinado antes do job `release`.
- SSL.com: um passo com a ação oficial do eSigner no job do Windows, usando quatro secrets (usuário, senha, ID da credencial e segredo TOTP).
- Em qualquer caso: carimbo de tempo (timestamp) na assinatura, para o executável continuar válido depois que o certificado vencer, e um passo de verificação com `signtool verify /pa`.

## Fontes

- Microsoft, opções de assinatura para apps Windows: https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options
- Microsoft, reputação do SmartScreen: https://learn.microsoft.com/windows/apps/package-and-deploy/smartscreen-reputation
- Relato de cadastro no Azure Artifact Signing (19/11/2026): https://www.williamjbowman.com/blog/2026/11/19/so-you-want-to-sign-up-for-azure-artifact-signing-formerly-trusted-signing/
- SignPath Foundation, termos: https://signpath.org/terms
- SSL.com, IV Code Signing: https://ssl.com/products/software-integrity/code-signing/iv/
- SSL.com, preços do eSigner: https://ssl.com/guide/esigner-pricing-for-code-signing/
- Custos de assinatura no CI por volume (julho de 2026): https://codenote.net/en/posts/windows-code-signing-ci-cost-per-signing-volume-2026/
- Certum Open Source na nuvem: https://certum.store/open-source-code-signing-on-simplysign.html
- Microsoft Store sem taxa para desenvolvedor individual (10/09/2025): https://blogs.windows.com/windowsdeveloper/2025/09/10/free-developer-registration-for-individual-developers-on-microsoft-store/

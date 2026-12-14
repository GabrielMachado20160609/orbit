# Estudo: contraste AA em todos os temas

Status: aplicado com a opção C (recomendada). Orbit Dark usa muted `#808389` e secondary `#aeb0b5`; Orbit Light usa muted `#6a6d73` e secondary `#47494e`. Os temas semeados que o usuário não editou são migrados ao abrir o app.

O teste `every_builtin_theme_meets_wcag_aa_for_text_on_all_text_backgrounds` (`crates/orbit-core/src/theme.rs`) exige 4.5:1 para primary, secondary e muted sobre root, chrome, sidebar, surface e input em todos os temas embutidos. As medições abaixo são do estudo original.

## Resumo

- Os quatro temas de terceiros (Nordic Frost, Midnight Plum, Solar Dusk, Warm Gruv) já passam em AA (4.5:1) para o texto muted em todas as superfícies onde ele aparece.
- Orbit Dark e Orbit Light ficam abaixo de AA de propósito: o token `text_muted` (fg-3 do layout minimalista) mede 3.4 a 3.9 no escuro e 2.8 a 3.2 no claro.
- Proponho três valores. A opção A é o menor ajuste que passa em todas as superfícies. A opção B dá uma folga para texto pequeno. A opção C passa como a A e também ajusta `text_secondary` para manter a distância visual entre os três níveis de texto.
- Minha recomendação é a C, porque na A e na B o muted do tema claro fica quase igual ao secondary e a hierarquia some.

## Como medi

Contraste WCAG 2.x (luminância relativa sRGB), com os valores resolvidos pelo `orbit-core` para cada tema embutido. O texto muted aparece em:

- `bg_root` (painel de conteúdo, paleta, rótulos de grupo);
- `bg_chrome` (barra superior e barra de status, via `status_bar_container`);
- `bg_surface` (cartões, paleta);
- `bg_input` (placeholder e ícone dos campos de texto).

`bg_surface_alt` só aparece como fundo de botão em hover (o texto passa a `text_primary`), código inline e trilho de slider, então não entra na exigência para o muted.

## Medição atual

| Tema | muted | root | chrome | surface | input |
|---|---|---|---|---|---|
| Orbit Dark | #6c6f76 | 3.72 | 3.91 | 3.49 | 3.42 |
| Orbit Light | #8d9096 | 3.20 | 2.78 | 3.20 | 2.83 |
| Nordic Frost | #9aa5ba | 5.88 | 5.50 | 4.67 | 6.20 |
| Midnight Plum | #9aa3c4 | 6.32 | 5.92 | 4.93 | 6.71 |
| Solar Dusk | #8ba1a3 | 6.05 | 5.72 | 4.78 | 6.43 |
| Warm Gruv | #a89984 | 5.90 | 5.52 | 4.72 | 6.28 |

O teste `all_six_builtin_themes_round_trip_toml_and_meet_contrast_targets` em `crates/orbit-core/src/theme.rs` já exige 4.5 nos quatro temas de terceiros e aceita 3.0 só no Orbit Dark e no Orbit Light.

## Opções

Todas as opções movem o muted na direção do secondary, sem mudar matiz. Os números são o pior caso entre root, chrome, surface e input.

| Opção | Orbit Dark | Orbit Light | Pior caso escuro | Pior caso claro |
|---|---|---|---|---|
| Atual | muted #6c6f76 | muted #8d9096 | 3.42 | 2.78 |
| A, mínima | muted #808389 | muted #6a6d73 | 4.53 | 4.51 |
| B, com folga | muted #85878e | muted #65686e | 4.80 | 4.85 |
| C, mínima com hierarquia | muted #808389, secondary #aeb0b5 | muted #6a6d73, secondary #47494e | 4.53 | 4.51 |

Distância entre secondary e muted (contraste entre os dois), que mostra quanto a hierarquia se preserva:

| | Atual | A | B | C |
|---|---|---|---|---|
| Orbit Dark | 2.00 | 1.51 | 1.42 | 1.75 |
| Orbit Light | 1.97 | 1.22 | 1.13 | 1.74 |

Na opção C o secondary do claro fica em 9.0 sobre o painel (antes 6.3) e o do escuro em 8.6 (antes 7.4). O primary não muda.

### O que cada opção custa

- A: a mudança mais discreta no escuro. No claro, atalhos e rótulos ficam quase tão escuros quanto as descrições.
- B: a mesma direção da A com cerca de 0.3 de margem, útil porque o muted é usado em 11.5 px (META) e o antialiasing reduz o contraste percebido. A hierarquia no claro fica ainda mais achatada.
- C: passa em AA como a A e mantém três níveis legíveis. Mexe em dois tokens em vez de um, então muda um pouco mais a tela inteira (descrições e abas inativas ficam mais claras no escuro e mais escuras no claro).

## Prévias

Mesma cena em todas: paleta Ctrl+K aberta sobre o terminal, com atalhos, rótulos de grupo, rodapé de dicas e barra de status em muted. A barra de status aparece escurecida pelo fundo modal da paleta.

### Orbit Dark

Atual

![Orbit Dark atual](images/contrast-aa/orbit-dark-atual.png)

![Detalhe atual](images/contrast-aa/orbit-dark-atual-detalhe.png)

Opção A

![Orbit Dark opção A](images/contrast-aa/orbit-dark-a.png)

![Detalhe opção A](images/contrast-aa/orbit-dark-a-detalhe.png)

Opção B

![Orbit Dark opção B](images/contrast-aa/orbit-dark-b.png)

![Detalhe opção B](images/contrast-aa/orbit-dark-b-detalhe.png)

Opção C

![Orbit Dark opção C](images/contrast-aa/orbit-dark-c.png)

![Detalhe opção C](images/contrast-aa/orbit-dark-c-detalhe.png)

### Orbit Light

Atual

![Orbit Light atual](images/contrast-aa/orbit-light-atual.png)

![Detalhe atual](images/contrast-aa/orbit-light-atual-detalhe.png)

Opção A

![Orbit Light opção A](images/contrast-aa/orbit-light-a.png)

![Detalhe opção A](images/contrast-aa/orbit-light-a-detalhe.png)

Opção B

![Orbit Light opção B](images/contrast-aa/orbit-light-b.png)

![Detalhe opção B](images/contrast-aa/orbit-light-b-detalhe.png)

Opção C

![Orbit Light opção C](images/contrast-aa/orbit-light-c.png)

![Detalhe opção C](images/contrast-aa/orbit-light-c-detalhe.png)

## Outros achados

- `fg-4` (números de linha e separadores de breadcrumb) mede 1.8 a 2.1. Separadores são decorativos e ficam fora da regra de texto. Números de linha carregam informação; se a meta for AA estrito, a saída é usar o muted neles e deixar o fg-4 só para separadores. Fica como decisão à parte.
- O acento do Orbit Light sobre o chrome mede 4.48, logo abaixo de 4.5. Só importa onde o acento vira texto sobre a barra superior; dá para resolver junto, escurecendo o acento claro em um passo (#4560e6 para #405be0 passa em 4.8).
- Solar Dusk: o acento como texto sobre `bg_surface` mede 4.12. Os outros temas de terceiros passam.

## Depois da escolha

1. Trocar os valores em `builtin_orbit_dark` e `builtin_orbit_light` (`crates/orbit-core/src/theme.rs`) e nas constantes `DARK` e `LIGHT` de `apps/orbit/src/theme.rs`.
2. Subir o mínimo do teste de contraste para 4.5 em todos os temas e incluir chrome e input na verificação.
3. Migrar arquivos de tema já semeados que o usuário não editou, do mesmo jeito que `legacy_orbit_dark_v1` faz hoje.
4. Navegação completa por teclado fica num PR separado, como pedido.

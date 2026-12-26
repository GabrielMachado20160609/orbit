//! "Sobre" page in Settings: version, license, project links and update check.

use iced::widget::{button, column, container, text};
use iced::{Alignment, Element, Length};

use crate::density::DensityMetrics;
use crate::i18n::{tr, trf};
use crate::settings_ui;
use crate::theme::{self, ThemeTokens};

pub const REPO_URL: &str = "https://github.com/cpracideli/orbit";
pub const RELEASES_URL: &str = "https://github.com/cpracideli/orbit/releases";
pub const ISSUES_URL: &str = "https://github.com/cpracideli/orbit/issues";
pub const LICENSE_URL: &str = "https://github.com/cpracideli/orbit/blob/main/LICENSE";
pub const BRANDS_URL: &str =
    "https://github.com/cpracideli/orbit/blob/main/assets/brands/README.md";
pub const PRIVACY_URL: &str = "https://github.com/cpracideli/orbit/blob/main/PRIVACY.md";
pub const SPONSOR_URL: &str = "https://github.com/sponsors/cpracideli";

#[derive(Debug, Clone)]
pub enum Msg {
    OpenUrl(&'static str),
    CheckUpdates,
}

/// "Windows x86_64", "Linux aarch64"...
fn platform() -> String {
    let os = match std::env::consts::OS {
        "windows" => "Windows",
        "linux" => "Linux",
        "macos" => "macOS",
        other => other,
    };
    format!("{os} {}", std::env::consts::ARCH)
}

fn link_button<'a>(label: &'a str, url: &'static str, tokens: ThemeTokens) -> Element<'a, Msg> {
    button(
        text(label)
            .size(12)
            .font(tokens.font_medium())
            .color(tokens.text_primary),
    )
    .padding([5, 12])
    .style(theme::secondary_button)
    .on_press(Msg::OpenUrl(url))
    .into()
}

fn value<'a>(s: String, tokens: ThemeTokens) -> Element<'a, Msg> {
    text(s)
        .size(13)
        .font(tokens.font_regular())
        .color(tokens.text_primary)
        .into()
}

pub fn view<'a>(
    update_available: Option<&str>,
    narrow: bool,
    density: DensityMetrics,
    tokens: ThemeTokens,
) -> Element<'a, Msg> {
    let version = env!("CARGO_PKG_VERSION");
    let update_note = match update_available {
        Some(latest) => trf("Nova versão disponível: {version}", &[("version", &latest)]),
        None => tr("Você pode verificar se há uma versão mais nova.").to_string(),
    };

    let identity = settings_ui::card(
        column![
            settings_ui::settings_row(
                "Orbit",
                tr("Terminal com blocos, agentes e orquestração em um só lugar."),
                value(format!("v{version}"), tokens),
                narrow,
                density,
                tokens,
            ),
            settings_ui::hairline(),
            settings_ui::settings_row(
                tr("Atualizações"),
                update_note,
                button(
                    text(tr("Verificar atualizações"))
                        .size(12)
                        .font(tokens.font_medium())
                        .color(tokens.text_primary),
                )
                .padding([5, 12])
                .style(theme::secondary_button)
                .on_press(Msg::CheckUpdates)
                .into(),
                narrow,
                density,
                tokens,
            ),
            settings_ui::hairline(),
            settings_ui::settings_row(
                tr("Plataforma"),
                tr("Sistema e arquitetura desta instalação."),
                value(platform(), tokens),
                narrow,
                density,
                tokens,
            ),
            settings_ui::hairline(),
            settings_ui::settings_row(
                tr("Licença"),
                tr("Software livre, distribuído sob a licença MIT."),
                link_button("MIT", LICENSE_URL, tokens),
                narrow,
                density,
                tokens,
            ),
            settings_ui::hairline(),
            settings_ui::settings_row(
                tr("Marcas"),
                tr("Os logos da OpenAI (no Codex), do Gemini CLI, do Claude e do Antigravity são marcas dos seus donos. O Orbit não é feito nem endossado por eles."),
                link_button(tr("Origem e regras"), BRANDS_URL, tokens),
                narrow,
                density,
                tokens,
            ),
        ]
        .spacing(0),
    );

    let links = settings_ui::card(
        column![
            settings_ui::settings_row(
                tr("Código-fonte"),
                "github.com/cpracideli/orbit",
                link_button(tr("Abrir no GitHub"), REPO_URL, tokens),
                narrow,
                density,
                tokens,
            ),
            settings_ui::hairline(),
            settings_ui::settings_row(
                tr("Notas de versão"),
                tr("O que mudou em cada release."),
                link_button(tr("Ver releases"), RELEASES_URL, tokens),
                narrow,
                density,
                tokens,
            ),
            settings_ui::hairline(),
            settings_ui::settings_row(
                tr("Reportar problema"),
                tr("Bugs e sugestões vão para as issues do projeto."),
                link_button(tr("Abrir issue"), ISSUES_URL, tokens),
                narrow,
                density,
                tokens,
            ),
            settings_ui::hairline(),
            settings_ui::settings_row(
                tr("Privacidade"),
                tr("Que dados o Orbit coleta e envia."),
                link_button(tr("Ler política"), PRIVACY_URL, tokens),
                narrow,
                density,
                tokens,
            ),
            settings_ui::hairline(),
            settings_ui::settings_row(
                tr("Apoiar o projeto"),
                tr("Doações ajudam a manter o Orbit gratuito e em desenvolvimento."),
                link_button(tr("Apoiar no GitHub"), SPONSOR_URL, tokens),
                narrow,
                density,
                tokens,
            ),
        ]
        .spacing(0),
    );

    container(
        column![identity, links]
            .spacing(16)
            .align_x(Alignment::Start),
    )
    .width(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_https_and_point_to_the_repo() {
        for url in [
            REPO_URL,
            RELEASES_URL,
            ISSUES_URL,
            LICENSE_URL,
            BRANDS_URL,
            PRIVACY_URL,
        ] {
            assert!(
                url.starts_with("https://github.com/cpracideli/orbit"),
                "{url}"
            );
        }
    }

    #[test]
    fn sponsor_url_is_the_github_sponsors_profile() {
        assert_eq!(SPONSOR_URL, "https://github.com/sponsors/cpracideli");
    }

    #[test]
    fn platform_names_os_and_arch() {
        assert!(platform().contains(std::env::consts::ARCH));
    }
}

//! Prévia rápida de link (Peek): Shift+clique num link do terminal abre uma
//! sobreposição flutuante com o título, a descrição e o texto de leitura da
//! página, baixados numa thread separada. Nada da página é executado; para
//! ver a página de verdade, o usuário abre no navegador integrado ou no do
//! sistema a partir da própria prévia.

use std::io::Read;
use std::time::Duration;

use iced::event::{self, Event};
use iced::keyboard::{self, key::Named, Key};
use iced::widget::text::Wrapping;
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, row, scrollable, text,
};
use iced::{Alignment, Element, Font, Length, Task};
use orbit_core::link_peek::{self, PagePreview};

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

const MAX_DOWNLOAD_BYTES: u64 = 2 * 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub enum Msg {
    Close,
    Noop,
    Loaded(u64, Result<PagePreview, String>),
    Open,
    OpenExternal,
    CopyLink,
}

pub enum Outcome {
    None,
    Closed,
    Open { url: String, external: bool },
    Copy(String),
}

#[derive(Debug, Clone)]
enum Phase {
    Loading,
    Loaded(PagePreview),
    Failed(String),
    /// Link com cara de golpe: não baixa nada, só mostra o aviso.
    Suspicious(String),
}

#[derive(Default)]
pub struct LinkPeek {
    open: bool,
    url: String,
    host: String,
    phase: Option<Phase>,
    generation: u64,
}

impl LinkPeek {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Abre a prévia de `url`. `suspicious` traz o motivo quando o link
    /// parece enganoso; nesse caso nada é baixado.
    pub fn open(&mut self, url: &str, suspicious: Option<String>) -> Task<Msg> {
        self.open = true;
        self.url = url.trim().to_string();
        self.host = host_of(&self.url);
        self.generation = self.generation.wrapping_add(1);
        if let Some(reason) = suspicious {
            self.phase = Some(Phase::Suspicious(reason));
            return Task::none();
        }
        self.phase = Some(Phase::Loading);
        let generation = self.generation;
        let url = self.url.clone();
        Task::perform(run_blocking(move || fetch_preview(&url)), move |res| {
            Msg::Loaded(
                generation,
                res.unwrap_or_else(|| Err(tr("Não foi possível carregar a prévia").to_string())),
            )
        })
    }

    pub fn close(&mut self) {
        self.open = false;
        self.phase = None;
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn update(&mut self, msg: Msg) -> Outcome {
        match msg {
            Msg::Noop => Outcome::None,
            Msg::Close => {
                self.close();
                Outcome::Closed
            }
            Msg::Loaded(generation, result) => {
                if self.open && generation == self.generation {
                    self.phase = Some(match result {
                        Ok(preview) => Phase::Loaded(preview),
                        Err(err) => Phase::Failed(err),
                    });
                }
                Outcome::None
            }
            Msg::Open | Msg::OpenExternal => {
                if !self.open {
                    return Outcome::None;
                }
                let url = self.url.clone();
                self.close();
                Outcome::Open {
                    url,
                    external: matches!(msg, Msg::OpenExternal),
                }
            }
            Msg::CopyLink => {
                if self.open {
                    Outcome::Copy(self.url.clone())
                } else {
                    Outcome::None
                }
            }
        }
    }

    pub fn view(&self, tokens: ThemeTokens, mono: Font, integrated: bool) -> Element<'_, Msg> {
        let title = match &self.phase {
            Some(Phase::Loaded(p)) => p.title.clone().unwrap_or_else(|| self.host.clone()),
            _ => self.host.clone(),
        };
        let site = match &self.phase {
            Some(Phase::Loaded(PagePreview {
                site_name: Some(site),
                ..
            })) if *site != title => site.clone(),
            _ => String::new(),
        };
        let header = row![
            icons::icon(Icon::Globe, 15.0, tokens.accent),
            text(title)
                .size(14)
                .font(tokens.font_medium())
                .color(tokens.text_primary)
                .wrapping(Wrapping::None),
            text(site)
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_muted)
                .wrapping(Wrapping::None),
            horizontal_space(),
            button(icons::icon(Icon::Copy, 13.0, tokens.text_muted))
                .padding([5, 6])
                .style(theme::icon_ghost_button)
                .on_press(Msg::CopyLink),
            button(icons::icon(Icon::Close, 12.0, tokens.text_muted))
                .padding([5, 6])
                .style(theme::icon_ghost_button)
                .on_press(Msg::Close),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let url_line = text(self.url.clone())
            .size(11)
            .font(mono)
            .color(tokens.text_muted)
            .wrapping(Wrapping::None);

        let body: Element<'_, Msg> = match &self.phase {
            None | Some(Phase::Loading) => notice(tr("Carregando a prévia..."), "", tokens),
            Some(Phase::Failed(err)) => notice(tr("Sem prévia para este link"), err, tokens),
            Some(Phase::Suspicious(reason)) => column![
                row![
                    icons::icon(Icon::Alert, 14.0, tokens.warning),
                    text(tr("Link suspeito: a prévia não foi carregada"))
                        .size(13)
                        .font(tokens.font_medium())
                        .color(tokens.warning),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text(reason.clone())
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.text_secondary),
            ]
            .spacing(6)
            .padding([16, 4])
            .into(),
            Some(Phase::Loaded(preview)) => view_preview(preview, tokens),
        };

        let primary_label = if integrated {
            tr("Abrir no navegador integrado")
        } else {
            tr("Abrir no navegador")
        };
        let mut actions = row![
            text(tr("Enter: Abrir"))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            text(tr("Esc: Fechar"))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            horizontal_space(),
        ]
        .spacing(14)
        .align_y(Alignment::Center);
        if integrated {
            actions = actions.push(
                button(text(tr("Navegador do sistema")).size(12))
                    .padding([5, 12])
                    .style(theme::secondary_button)
                    .on_press(Msg::OpenExternal),
            );
        }
        actions = actions.push(
            button(
                row![
                    icons::icon(Icon::ExternalLink, 12.0, tokens.text_primary),
                    text(primary_label).size(12),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([5, 12])
            .style(theme::primary_button)
            .on_press(Msg::Open),
        );

        container(
            column![
                header,
                url_line,
                horizontal_rule(1).style(theme::subtle_rule),
                body,
                horizontal_rule(1).style(theme::subtle_rule),
                actions,
            ]
            .spacing(10),
        )
        .padding(14)
        .width(Length::Fixed(720.0))
        .max_height(600.0)
        .style(theme::palette_card)
        .into()
    }
}

fn view_preview(preview: &PagePreview, tokens: ThemeTokens) -> Element<'_, Msg> {
    let mut col = column![].spacing(10).padding([4, 12]);
    if let Some(desc) = &preview.description {
        col = col.push(
            text(desc.clone())
                .size(13)
                .font(tokens.font_regular())
                .color(tokens.text_secondary),
        );
    }
    for p in &preview.paragraphs {
        col = col.push(if p.heading {
            text(p.text.clone())
                .size(14)
                .font(tokens.font_medium())
                .color(tokens.text_primary)
        } else {
            text(p.text.clone())
                .size(13)
                .font(tokens.font_regular())
                .color(tokens.text_primary)
        });
    }
    if preview.description.is_none() && preview.paragraphs.is_empty() {
        return notice(
            tr("A página não tem texto para mostrar"),
            tr("Ela pode depender de scripts. Abra no navegador para ver o conteúdo."),
            tokens,
        );
    }
    scrollable(col)
        .height(Length::Fill)
        .style(theme::subtle_scrollbar)
        .into()
}

fn notice<'a>(title: &str, detail: &str, tokens: ThemeTokens) -> Element<'a, Msg> {
    let mut col = column![text(title.to_string())
        .size(13)
        .font(tokens.font_medium())
        .color(tokens.text_secondary)]
    .spacing(6)
    .align_x(Alignment::Center);
    if !detail.is_empty() {
        col = col.push(
            text(detail.to_string())
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
        );
    }
    container(col)
        .padding([28, 12])
        .center_x(Length::Fill)
        .into()
}

/// Host do link, sem esquema, credenciais nem porta padrão.
pub fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = host
        .strip_suffix(":443")
        .or_else(|| host.strip_suffix(":80"))
        .unwrap_or(host);
    host.trim_start_matches("www.").to_ascii_lowercase()
}

fn fetch_preview(url: &str) -> Result<PagePreview, String> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(tr("Só links http e https têm prévia").to_string());
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(FETCH_TIMEOUT)
        .redirect(reqwest::redirect::Policy::limited(5))
        .user_agent(concat!(
            "Mozilla/5.0 (compatible; Orbit/",
            env!("CARGO_PKG_VERSION"),
            " link preview)"
        ))
        .build()
        .map_err(|e| trf("Falha ao preparar a conexão: {err}", &[("err", &e)]))?;
    let resp = client
        .get(url)
        .header(
            reqwest::header::ACCEPT,
            "text/html,text/plain;q=0.9,*/*;q=0.1",
        )
        .send()
        .map_err(|e| {
            if e.is_timeout() {
                tr("A página demorou demais para responder").to_string()
            } else {
                tr("Não foi possível conectar à página").to_string()
            }
        })?;
    let status = resp.status();
    if !status.is_success() {
        return Err(trf(
            "A página respondeu com o código {code}",
            &[("code", &status.as_u16())],
        ));
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if !link_peek::is_previewable_content_type(&content_type) {
        let mime = content_type.split(';').next().unwrap_or("").trim();
        return Err(trf(
            "Este tipo de conteúdo não tem prévia ({mime})",
            &[("mime", &mime)],
        ));
    }
    let mut bytes = Vec::new();
    resp.take(MAX_DOWNLOAD_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|_| tr("A leitura da página foi interrompida").to_string())?;
    let body = String::from_utf8_lossy(&bytes);
    let plain = content_type.to_ascii_lowercase().starts_with("text/plain");
    Ok(if plain {
        link_peek::extract_plain_text(&body)
    } else {
        link_peek::extract_preview(&body)
    })
}

pub fn key_msg(event: &Event, status: event::Status) -> Option<Msg> {
    let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event else {
        return None;
    };
    match key {
        Key::Named(Named::Escape) => Some(Msg::Close),
        Key::Named(Named::Enter) if status == event::Status::Ignored => {
            Some(if modifiers.shift() {
                Msg::OpenExternal
            } else {
                Msg::Open
            })
        }
        _ => None,
    }
}

/// Roda `f` numa thread dedicada e devolve o resultado sem bloquear a UI.
async fn run_blocking<T, F>(f: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::Builder::new()
        .name("orbit-peek".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .ok()?;
    rx.await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_strips_scheme_credentials_and_default_port() {
        assert_eq!(host_of("https://www.Example.com/a?b#c"), "example.com");
        assert_eq!(host_of("http://user:pw@host.dev:80/x"), "host.dev");
        assert_eq!(host_of("https://api.site.io:8443"), "api.site.io:8443");
    }

    #[test]
    fn suspicious_link_is_not_fetched_and_stale_results_are_ignored() {
        let mut peek = LinkPeek::default();
        let _ = peek.open("https://exemplo.com", Some("motivo".into()));
        assert!(matches!(peek.phase, Some(Phase::Suspicious(_))));

        let _ = peek.open("https://exemplo.com", None);
        let stale = peek.generation.wrapping_sub(1);
        peek.update(Msg::Loaded(stale, Ok(PagePreview::default())));
        assert!(matches!(peek.phase, Some(Phase::Loading)));
        let current = peek.generation;
        peek.update(Msg::Loaded(current, Err("x".into())));
        assert!(matches!(peek.phase, Some(Phase::Failed(_))));
    }

    #[test]
    fn open_actions_close_and_report_target() {
        let mut peek = LinkPeek::default();
        let _ = peek.open("https://exemplo.com/a", Some("x".into()));
        match peek.update(Msg::OpenExternal) {
            Outcome::Open { url, external } => {
                assert_eq!(url, "https://exemplo.com/a");
                assert!(external);
            }
            _ => panic!("esperava Open"),
        }
        assert!(!peek.is_open());
        assert!(matches!(peek.update(Msg::Open), Outcome::None));
    }

    #[test]
    fn non_http_links_are_refused_without_network() {
        assert!(fetch_preview("ftp://exemplo.com").is_err());
    }
}

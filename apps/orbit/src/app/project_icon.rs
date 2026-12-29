//! Ícone de um projeto: a pasta padrão, um dos ícones do Orbit ou uma imagem escolhida.
//!
//! [`Workspace::icon`] guarda `icon:<nome>` ou `image:<arquivo>`; a imagem é copiada para
//! `project-icons/` na pasta de configuração, então mover o original não a quebra. Um valor
//! desconhecido ou um arquivo que sumiu mostram a pasta.

use super::*;
use iced::widget::image::Handle;
use iced::widget::{column, row};

/// Ícones que um projeto pode usar; o nome é o que fica salvo.
const BUILTIN: &[(&str, Icon)] = &[
    ("terminal", Icon::Terminal),
    ("globe", Icon::Globe),
    ("cloud", Icon::Cloud),
    ("package", Icon::Package),
    ("container", Icon::Container),
    ("phone", Icon::Smartphone),
    ("code", Icon::FileCode),
    ("image", Icon::Image),
    ("zap", Icon::Zap),
    ("star", Icon::Star),
    ("agent", Icon::Agent),
    ("branch", Icon::GitBranch),
];

const DIR: &str = "project-icons";
/// Lado da imagem guardada em memória, folga para telas de alta densidade.
const THUMB: u32 = 64;
/// Maior arquivo aceito.
const MAX_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Debug, Clone)]
pub(crate) enum ProjectIconMsg {
    /// Abre ou fecha o seletor do projeto.
    Menu(WorkspaceId),
    Builtin(WorkspaceId, Option<&'static str>),
    PickImage(WorkspaceId),
    ImagePicked(WorkspaceId, Option<PathBuf>),
}

fn builtin(value: &str) -> Option<Icon> {
    let name = value.strip_prefix("icon:")?;
    BUILTIN.iter().find(|(n, _)| *n == name).map(|(_, i)| *i)
}

fn load_thumbnail(path: &Path) -> Option<image::RgbaImage> {
    if std::fs::metadata(path).ok()?.len() > MAX_BYTES {
        return None;
    }
    // Pelo conteúdo, não pela extensão do arquivo.
    let data = std::fs::read(path).ok()?;
    let thumb = image::load_from_memory(&data)
        .ok()?
        .thumbnail(THUMB, THUMB)
        .into_rgba8();
    Some(thumb)
}

/// A project image, already downscaled, with the [`Workspace::icon`] value that requested it.
#[derive(Debug, Clone)]
pub struct LoadedImage {
    workspace_id: WorkspaceId,
    icon: String,
    image: Handle,
}

fn handle(image: image::RgbaImage) -> Handle {
    let (width, height) = image.dimensions();
    Handle::from_rgba(width, height, image.into_raw())
}

async fn pick_image() -> Option<PathBuf> {
    rfd::AsyncFileDialog::new()
        .set_title(tr("Escolher imagem do projeto"))
        .add_filter(tr("Imagens"), &["png", "jpg", "jpeg", "webp"])
        .pick_file()
        .await
        .map(|handle| handle.path().to_path_buf())
}

impl OrbitApp {
    fn icon_file(&self, value: &str) -> Option<PathBuf> {
        let name = value.strip_prefix("image:")?;
        // Só um nome de arquivo: um `state.json` editado não aponta para fora da pasta.
        let name = Path::new(name).file_name()?;
        Some(self.storage.config_dir().join(DIR).join(name))
    }

    /// Reads the project images off the window thread, once, at app startup.
    pub(super) fn load_project_images_task(&self) -> Task<Message> {
        let files: Vec<(WorkspaceId, String, PathBuf)> = self
            .workspaces
            .iter()
            .filter_map(|ws| {
                let icon = ws.icon.clone()?;
                let path = self.icon_file(&icon)?;
                Some((ws.id, icon, path))
            })
            .collect();
        if files.is_empty() {
            return Task::none();
        }
        Task::perform(
            git_panel::run_blocking(move || {
                files
                    .into_iter()
                    .filter_map(|(workspace_id, icon, path)| {
                        Some(LoadedImage {
                            workspace_id,
                            icon,
                            image: handle(load_thumbnail(&path)?),
                        })
                    })
                    .collect()
            }),
            |images: Option<Vec<LoadedImage>>| {
                Message::StartupProjectImagesLoaded(images.unwrap_or_default())
            },
        )
    }

    /// A project removed, or whose icon changed while the image was loading, is left as is.
    pub(super) fn apply_project_images(&mut self, images: Vec<LoadedImage>) {
        for loaded in images {
            let current = self
                .workspaces
                .iter()
                .any(|w| w.id == loaded.workspace_id && w.icon.as_ref() == Some(&loaded.icon));
            if current {
                self.project_images
                    .entry(loaded.workspace_id)
                    .or_insert(loaded.image);
            }
        }
    }

    /// Apaga a cópia da imagem de um projeto (ícone trocado ou projeto removido).
    pub(super) fn forget_project_image(&mut self, id: WorkspaceId) {
        self.project_images.remove(&id);
        let file = self
            .workspaces
            .iter()
            .find(|w| w.id == id)
            .and_then(|w| self.icon_file(w.icon.as_deref()?));
        if let Some(file) = file {
            let _ = std::fs::remove_file(file);
        }
    }

    pub(super) fn workspace_icon<'a>(
        &self,
        ws: &Workspace,
        size: f32,
        color: Color,
    ) -> Element<'a, Message> {
        if let Some(handle) = self.project_images.get(&ws.id) {
            return iced::widget::image(handle.clone())
                .width(Length::Fixed(size))
                .height(Length::Fixed(size))
                .into();
        }
        let icon = ws.icon.as_deref().and_then(builtin).unwrap_or(Icon::Folder);
        icons::icon(icon, size, color)
    }

    fn set_project_icon(&mut self, id: WorkspaceId, value: Option<String>) {
        if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == id) {
            ws.icon = value;
        }
        self.icon_menu = None;
        self.persist_state();
    }

    /// Guarda a miniatura da imagem escolhida na pasta do Orbit e a usa no projeto.
    fn use_project_image(&mut self, id: WorkspaceId, source: &Path) -> Result<(), String> {
        let thumb = load_thumbnail(source).ok_or_else(|| {
            tr("Não foi possível usar essa imagem. Escolha um PNG, JPEG ou WebP de até 10 MB.")
                .to_string()
        })?;
        let name = format!("{id}.png");
        let dir = self.storage.config_dir().join(DIR);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        // Grava antes de apagar: se falhar, o projeto continua com a imagem anterior.
        thumb.save(dir.join(&name)).map_err(|e| e.to_string())?;
        let value = format!("image:{name}");
        let replaced = self
            .workspaces
            .iter()
            .find(|w| w.id == id)
            .is_some_and(|w| w.icon.as_deref() != Some(value.as_str()));
        if replaced {
            self.forget_project_image(id);
        }
        self.set_project_icon(id, Some(value));
        self.project_images.insert(id, handle(thumb));
        Ok(())
    }

    pub(super) fn handle_project_icon(&mut self, msg: ProjectIconMsg) -> Task<Message> {
        match msg {
            ProjectIconMsg::Menu(id) => {
                self.icon_menu = (self.icon_menu != Some(id)).then_some(id);
            }
            ProjectIconMsg::Builtin(id, name) => {
                self.forget_project_image(id);
                self.set_project_icon(id, name.map(|n| format!("icon:{n}")));
            }
            ProjectIconMsg::PickImage(id) => {
                return Task::perform(pick_image(), move |path| {
                    Message::ProjectIcon(ProjectIconMsg::ImagePicked(id, path))
                });
            }
            ProjectIconMsg::ImagePicked(id, Some(path)) => {
                if let Err(err) = self.use_project_image(id, &path) {
                    self.block_notice = Some(err);
                }
            }
            ProjectIconMsg::ImagePicked(_, None) => {}
        }
        Task::none()
    }

    /// Seletor mostrado abaixo do projeto na barra lateral.
    pub(super) fn view_icon_menu<'a>(&self, id: WorkspaceId) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        let msg = Message::ProjectIcon;
        let mut grid = column![].spacing(2);
        for line in BUILTIN.chunks(6) {
            let mut icons_row = row![].spacing(2);
            for (name, icon) in line {
                icons_row = icons_row.push(
                    button(icons::icon(*icon, 15.0, tokens.text_secondary))
                        .padding(6)
                        .style(theme::icon_ghost_button)
                        .on_press(msg(ProjectIconMsg::Builtin(id, Some(name)))),
                );
            }
            grid = grid.push(icons_row);
        }
        let entry = |icon: Icon, label: &'static str, on: ProjectIconMsg| {
            button(
                row![
                    icons::icon(icon, 12.0, tokens.text_secondary),
                    ui_text(tr(label), tokens).size(12),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([5, 8])
            .style(theme::nav_item_button(false))
            .on_press(msg(on))
        };
        container(
            column![]
                .push_maybe(self.hide_menu_entry(id))
                .push(grid)
                .push(entry(
                    Icon::Image,
                    "Escolher imagem…",
                    ProjectIconMsg::PickImage(id),
                ))
                .push(entry(
                    Icon::Folder,
                    "Voltar à pasta",
                    ProjectIconMsg::Builtin(id, None),
                ))
                .spacing(4),
        )
        .padding(4)
        .width(Length::Fill)
        .style(theme::palette_card)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_icon_values_fall_back_to_the_folder() {
        assert_eq!(builtin("icon:cloud"), Some(Icon::Cloud));
        assert_eq!(builtin("icon:sumiu"), None);
        assert_eq!(builtin("image:a.png"), None);
        for (i, (name, _)) in BUILTIN.iter().enumerate() {
            assert!(BUILTIN[i + 1..].iter().all(|(n, _)| n != name), "{name}");
        }
    }
}

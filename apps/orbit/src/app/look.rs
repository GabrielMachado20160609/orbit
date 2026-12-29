//! Choosing how the Orbit map and the agents look. The same editor shows beside the map
//! (**Customize**), where every choice appears right away, and in Settings > Appearance.
//!
//! Pictures chosen by the user are cut square and copied to `look-images/` in Orbit's folder, so
//! moving the original does not break them. `config.toml` keeps only the file name.

use super::*;
use iced::widget::{column, row};
use orbit_core::{
    AgentShape, PlanetColor, PlanetLook, PlanetTexture, ProjectShape, ProviderLook, ProviderPicture,
};

use crate::density::DensityMetrics;
use crate::look_art::{self, Picture, Skin};

const DIR: &str = "look-images";
/// Largest file accepted.
const MAX_BYTES: u64 = 30 * 1024 * 1024;
/// Planet in a tile of the gallery, and the tile around it.
const PREVIEW: f32 = 44.0;
const TILE: f32 = 84.0;

/// Whose look is being edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    Project(WorkspaceId),
    Agent(AgentKind),
}

#[derive(Debug, Clone)]
pub enum Msg {
    Agents(AgentShape),
    Projects(ProjectShape),
    Stars(bool),
    /// Opens the gallery of a project or agent, or closes it.
    Edit(Subject),
    Texture(Subject, PlanetTexture),
    Color(Subject, PlanetColor),
    Picture(AgentKind, ProviderPicture),
    PickImage(Subject),
    ImagePicked(Subject, Option<PathBuf>),
    ImageReady(Subject, Result<Arc<Picture>, String>),
    /// Pictures read from disk at startup or after an outside edit of `config.toml`.
    Loaded(Vec<Arc<Picture>>),
    Reset(Subject),
}

#[derive(Default)]
pub(super) struct LookState {
    editing: Option<Subject>,
    pictures: HashMap<String, Arc<Picture>>,
    error: Option<String>,
}

impl LookState {
    pub(super) fn edit(&mut self, subject: Subject) {
        self.editing = Some(subject);
        self.error = None;
    }
}

/// Only a file name: an edited `config.toml` does not point outside the folder.
fn picture_file(dir: &Path, name: &str) -> Option<PathBuf> {
    Some(dir.join(Path::new(name).file_name()?))
}

fn read_picture(path: &Path, name: String) -> Option<(image::DynamicImage, Picture)> {
    if std::fs::metadata(path).ok()?.len() > MAX_BYTES {
        return None;
    }
    // By its content, not by the extension of the file.
    let image = image::load_from_memory(&std::fs::read(path).ok()?).ok()?;
    let picture = Picture::new(name, &image);
    Some((image, picture))
}

/// Copies the chosen image, cut and reduced, to Orbit's folder.
fn import_picture(source: &Path, dir: &Path) -> Result<Arc<Picture>, String> {
    let name = format!("{}.png", uuid::Uuid::new_v4());
    let (image, picture) = read_picture(source, name.clone()).ok_or_else(|| {
        tr("Não foi possível usar essa imagem. Escolha um PNG, JPEG ou WebP de até 30 MB.")
            .to_string()
    })?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let side = look_art::PICTURE_SIDE;
    image
        .resize_to_fill(side, side, image::imageops::FilterType::Triangle)
        .save(dir.join(&name))
        .map_err(|e| e.to_string())?;
    Ok(Arc::new(picture))
}

async fn pick_image() -> Option<PathBuf> {
    rfd::AsyncFileDialog::new()
        .set_title(tr("Escolher imagem"))
        .add_filter(tr("Imagens"), &["png", "jpg", "jpeg", "webp"])
        .pick_file()
        .await
        .map(|handle| handle.path().to_path_buf())
}

impl OrbitApp {
    fn look_dir(&self) -> PathBuf {
        self.storage.config_dir().join(DIR)
    }

    /// Reads, off the window thread, the pictures in use that are not in memory yet.
    pub(super) fn load_look_pictures(&self) -> Task<Message> {
        let dir = self.look_dir();
        let missing: Vec<String> = self
            .config
            .look
            .images()
            .filter(|name| !self.look.pictures.contains_key(*name))
            .map(str::to_string)
            .collect();
        if missing.is_empty() {
            return Task::none();
        }
        Task::perform(
            git_panel::run_blocking(move || {
                missing
                    .into_iter()
                    .filter_map(|name| {
                        let (_, picture) = read_picture(&picture_file(&dir, &name)?, name)?;
                        Some(Arc::new(picture))
                    })
                    .collect()
            }),
            |pictures: Option<Vec<_>>| Message::Look(Msg::Loaded(pictures.unwrap_or_default())),
        )
    }

    /// Makes the marks of the agents across the app follow the current choices and theme.
    pub(super) fn apply_provider_pictures(&self) {
        // Global to the process: a test that builds the app must not change the others.
        if !cfg!(test) {
            look_art::use_provider_pictures(
                &self.config.look,
                &self.look.pictures,
                self.active_tokens.accent,
            );
        }
    }

    fn look_image(&self, subject: Subject) -> Option<String> {
        match subject {
            Subject::Project(id) => self.config.look.planet_of(id).image,
            Subject::Agent(kind) => self.config.look.provider_of(kind).image,
        }
    }

    fn drop_picture(&mut self, name: &str) {
        self.look.pictures.remove(name);
        if let Some(file) = picture_file(&self.look_dir(), name) {
            let _ = std::fs::remove_file(file);
        }
    }

    /// Deletes every picture in use, before the settings go back to the defaults.
    pub(super) fn drop_look_pictures(&mut self) {
        let names: Vec<String> = self.config.look.images().map(str::to_string).collect();
        for name in names {
            self.drop_picture(&name);
        }
    }

    /// Forgets the look of a removed project, picture included.
    pub(super) fn forget_project_look(&mut self, id: WorkspaceId) {
        if self.look.editing == Some(Subject::Project(id)) {
            self.look.editing = None;
        }
        if self.config.look.planet_of(id) != PlanetLook::default() {
            self.reset_look(Subject::Project(id));
            self.persist_config();
        }
    }

    fn reset_look(&mut self, subject: Subject) {
        if let Some(name) = self.look_image(subject) {
            self.drop_picture(&name);
        }
        match subject {
            Subject::Project(id) => self.config.look.set_planet(id, PlanetLook::default()),
            Subject::Agent(kind) => self.config.look.set_provider(kind, ProviderLook::default()),
        }
    }

    pub(super) fn handle_look(&mut self, msg: Msg) -> Task<Message> {
        self.look.error = None;
        match msg {
            Msg::Edit(subject) => {
                self.look.editing = (self.look.editing != Some(subject)).then_some(subject);
                return Task::none();
            }
            Msg::PickImage(subject) => {
                return Task::perform(pick_image(), move |path| {
                    Message::Look(Msg::ImagePicked(subject, path))
                });
            }
            Msg::ImagePicked(_, None) => return Task::none(),
            Msg::ImagePicked(subject, Some(path)) => {
                let dir = self.look_dir();
                return Task::perform(
                    git_panel::run_blocking(move || import_picture(&path, &dir)),
                    move |result| {
                        let failed = || {
                            Err(tr("Não foi possível usar essa imagem. Escolha um PNG, JPEG ou WebP de até 30 MB.").to_string())
                        };
                        Message::Look(Msg::ImageReady(subject, result.unwrap_or_else(failed)))
                    },
                );
            }
            Msg::ImageReady(_, Err(why)) => {
                self.look.error = Some(why);
                return Task::none();
            }
            Msg::ImageReady(subject, Ok(picture)) => self.use_picture(subject, picture),
            Msg::Loaded(pictures) => {
                for picture in pictures {
                    self.look.pictures.insert(picture.name.clone(), picture);
                }
                self.apply_provider_pictures();
                return Task::none();
            }
            Msg::Agents(shape) => self.config.look.agents = shape,
            Msg::Projects(shape) => self.config.look.projects = shape,
            Msg::Stars(on) => self.config.look.stars = on,
            Msg::Texture(subject, PlanetTexture::Image) if self.look_image(subject).is_none() => {
                return self.handle_look(Msg::PickImage(subject));
            }
            Msg::Texture(subject, texture) => self.set_texture(subject, texture),
            Msg::Color(subject, color) => match subject {
                Subject::Project(id) => {
                    let mut look = self.config.look.planet_of(id);
                    look.color = color;
                    self.config.look.set_planet(id, look);
                }
                Subject::Agent(kind) => {
                    let mut look = self.config.look.provider_of(kind);
                    look.color = color;
                    self.show_planets_for(&look);
                    self.config.look.set_provider(kind, look);
                }
            },
            Msg::Picture(kind, ProviderPicture::Image)
                if self.look_image(Subject::Agent(kind)).is_none() =>
            {
                return self.handle_look(Msg::PickImage(Subject::Agent(kind)));
            }
            Msg::Picture(kind, picture) => {
                let mut look = self.config.look.provider_of(kind);
                look.picture = picture;
                self.config.look.set_provider(kind, look);
            }
            Msg::Reset(subject) => self.reset_look(subject),
        }
        self.apply_provider_pictures();
        self.persist_config();
        Task::none()
    }

    fn set_texture(&mut self, subject: Subject, texture: PlanetTexture) {
        match subject {
            Subject::Project(id) => {
                let mut look = self.config.look.planet_of(id);
                look.texture = texture;
                self.config.look.set_planet(id, look);
                // A ball has no texture: the choice would not show.
                self.config.look.projects = ProjectShape::Planet;
            }
            Subject::Agent(kind) => {
                let mut look = self.config.look.provider_of(kind);
                look.texture = texture;
                if look.picture == ProviderPicture::Ball {
                    look.picture = ProviderPicture::Planet;
                }
                self.show_planets_for(&look);
                self.config.look.set_provider(kind, look);
            }
        }
    }

    /// The planet of an agent was changed: if it shows nowhere, the map starts showing it.
    fn show_planets_for(&mut self, look: &ProviderLook) {
        let shown = matches!(
            look.picture,
            ProviderPicture::Planet | ProviderPicture::Ball
        );
        if !shown {
            self.config.look.agents = AgentShape::Planet;
        }
    }

    fn use_picture(&mut self, subject: Subject, picture: Arc<Picture>) {
        let name = picture.name.clone();
        let old = self.look_image(subject);
        match subject {
            Subject::Project(id) => {
                let mut look = self.config.look.planet_of(id);
                look.texture = PlanetTexture::Image;
                look.image = Some(name.clone());
                self.config.look.set_planet(id, look);
                self.config.look.projects = ProjectShape::Planet;
            }
            Subject::Agent(kind) => {
                let mut look = self.config.look.provider_of(kind);
                look.picture = ProviderPicture::Image;
                look.image = Some(name.clone());
                self.config.look.set_provider(kind, look);
            }
        }
        self.look.pictures.insert(name, picture);
        if let Some(old) = old {
            self.drop_picture(&old);
        }
    }

    /// The planet of the project at `hue` in the list of projects.
    pub(super) fn project_skin(&self, id: WorkspaceId, hue: usize) -> Skin {
        let look = self.config.look.planet_of(id);
        let picture = look
            .image
            .as_ref()
            .and_then(|name| self.look.pictures.get(name))
            .cloned();
        look_art::project_skin(&look, hue, picture, &self.active_tokens)
    }

    pub(super) fn agent_skin(&self, kind: Option<AgentKind>) -> Skin {
        let look = kind.map(|k| self.config.look.provider_of(k));
        look_art::agent_skin(
            &look.unwrap_or_default(),
            kind,
            self.active_tokens.accent,
            self.active_tokens.is_light,
        )
    }

    /// The editor. `narrow` puts the controls under their labels.
    pub(super) fn view_look_editor(
        &self,
        narrow: bool,
        density: DensityMetrics,
    ) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let look = &self.config.look;
        let shapes = settings_ui::card(column![
            settings_ui::section_title(tr("Órbita"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![
                settings_ui::settings_row(
                    tr("Agentes na Órbita"),
                    tr("Bolinha na cor do estado, um planeta ou a imagem do provider. Nos dois últimos, o estado é o anel em volta."),
                    segments(AgentShape::ALL, look.agents, AgentShape::label, Msg::Agents, tokens),
                    narrow,
                    density,
                    tokens,
                ),
                settings_ui::settings_row(
                    tr("Projetos na Órbita"),
                    tr("Planeta com textura ou uma bolinha simples."),
                    segments(
                        ProjectShape::ALL,
                        look.projects,
                        ProjectShape::label,
                        Msg::Projects,
                        tokens,
                    ),
                    narrow,
                    density,
                    tokens,
                ),
                settings_ui::settings_row(
                    tr("Estrelas no fundo"),
                    tr("Céu estrelado atrás do mapa."),
                    toggler(look.stars)
                        .size(18)
                        .on_toggle(|on| Message::Look(Msg::Stars(on)))
                        .into(),
                    narrow,
                    density,
                    tokens,
                ),
            ]),
        ]);

        let mut projects = row![].spacing(8);
        for (hue, workspace) in self.workspaces.iter().enumerate() {
            let subject = Subject::Project(workspace.id);
            // A hidden project still shows on the map while an agent works, and a click there
            // brings it here.
            if workspace.hidden && self.look.editing != Some(subject) {
                continue;
            }
            projects = projects.push(tile(
                planet_preview(&self.project_skin(workspace.id, hue), tokens),
                truncate_single_line(&workspace.name, 22),
                self.look.editing == Some(subject),
                Msg::Edit(subject),
                tokens,
            ));
        }
        let open_project = self.workspaces.iter().enumerate().find_map(|(hue, w)| {
            let subject = Subject::Project(w.id);
            (self.look.editing == Some(subject)).then_some((subject, hue))
        });
        let projects = settings_ui::card(
            column![
                settings_ui::section_title(tr("Planeta de cada projeto"), tokens),
                hint(
                    tr("Escolha um projeto para trocar a textura e a cor."),
                    tokens
                ),
                projects.wrap(),
            ]
            .push_maybe(open_project.map(|(subject, hue)| self.view_planet_choices(subject, hue)))
            .push(Space::with_height(8))
            .spacing(10),
        );

        let mut agents = row![].spacing(8);
        for kind in AgentKind::ALL {
            let subject = Subject::Agent(*kind);
            let mark = icons::icon(icons::agent_icon(*kind), 30.0, tokens.text_secondary);
            agents = agents.push(tile(
                container(mark)
                    .center_x(Length::Fixed(PREVIEW))
                    .center_y(Length::Fixed(PREVIEW))
                    .into(),
                agent_name(*kind).to_string(),
                self.look.editing == Some(subject),
                Msg::Edit(subject),
                tokens,
            ));
        }
        let open_agent = match self.look.editing {
            Some(Subject::Agent(kind)) => Some(kind),
            _ => None,
        };
        let agents = settings_ui::card(
            column![
                settings_ui::section_title(tr("Imagem de cada agente"), tokens),
                hint(
                    tr("Vale nas abas, nos cartões e nas listas deste computador. Na Órbita, aparece com a opção Imagem do provider."),
                    tokens
                ),
                agents.wrap(),
            ]
            .push_maybe(open_agent.map(|kind| self.view_agent_choices(kind)))
            .push(Space::with_height(8))
            .spacing(10),
        );
        column![shapes, projects, agents].spacing(16).into()
    }

    fn view_agent_choices(&self, kind: AgentKind) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let look = self.config.look.provider_of(kind);
        let subject = Subject::Agent(kind);
        let mut picture = row![segments(
            ProviderPicture::ALL,
            look.picture,
            ProviderPicture::label,
            move |p| Msg::Picture(kind, p),
            tokens,
        )]
        .spacing(8)
        .align_y(Alignment::Center);
        if look.picture == ProviderPicture::Image {
            picture = picture.push(text_action(
                tr("Trocar imagem…"),
                Msg::PickImage(subject),
                tokens,
            ));
        }
        column![picture.wrap(), self.view_planet_choices(subject, 0)]
            .spacing(12)
            .into()
    }

    /// Textures and colors, shown on the planet being edited.
    fn view_planet_choices(&self, subject: Subject, hue: usize) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let (skin, texture, color) = match subject {
            Subject::Project(id) => {
                let look = self.config.look.planet_of(id);
                (self.project_skin(id, hue), look.texture, look.color)
            }
            Subject::Agent(kind) => {
                let look = self.config.look.provider_of(kind);
                (self.agent_skin(Some(kind)), look.texture, look.color)
            }
        };
        let mut textures = row![].spacing(8);
        for option in PlanetTexture::ALL {
            // The tile shows what the click gives, with the color already picked, if any.
            let shown = match subject {
                Subject::Project(id) => {
                    let mut look = self.config.look.planet_of(id);
                    look.texture = *option;
                    let picture = look
                        .image
                        .as_ref()
                        .and_then(|name| self.look.pictures.get(name))
                        .cloned();
                    look_art::project_skin(&look, hue, picture, &tokens)
                }
                Subject::Agent(kind) => {
                    if *option == PlanetTexture::Image {
                        continue;
                    }
                    let mut look = self.config.look.provider_of(kind);
                    look.texture = *option;
                    look_art::agent_skin(&look, Some(kind), tokens.accent, tokens.is_light)
                }
            };
            let preview = if *option == PlanetTexture::Image && shown.picture.is_none() {
                container(icons::icon(Icon::Image, 20.0, tokens.text_secondary))
                    .center_x(Length::Fixed(PREVIEW))
                    .center_y(Length::Fixed(PREVIEW))
                    .into()
            } else {
                planet_preview(&shown, tokens)
            };
            textures = textures.push(tile(
                preview,
                tr(option.label()).to_string(),
                texture == *option,
                Msg::Texture(subject, *option),
                tokens,
            ));
        }

        let mut colors = row![].spacing(4).align_y(Alignment::Center);
        for option in PlanetColor::ALL {
            let Some(shown) = look_art::color_of(*option, tokens.accent, tokens.is_light) else {
                continue;
            };
            let swatch = container(
                container(Space::new(Length::Fixed(22.0), Length::Fixed(22.0)))
                    .style(theme::accent_swatch(shown)),
            )
            .padding(3)
            .style(theme::accent_swatch_ring(shown, color == *option));
            colors = colors.push(tooltip(
                button(swatch)
                    .padding(0)
                    .style(theme::bare_button)
                    .on_press(Message::Look(Msg::Color(subject, *option))),
                container(ui_text(tr(option.label()), tokens).size(type_scale::LABEL))
                    .padding([4, 8])
                    .style(theme::tooltip_box),
                tooltip::Position::Bottom,
            ));
        }
        colors = colors.push(
            button(
                ui_text(tr("Automática"), tokens)
                    .size(type_scale::META)
                    .wrapping(Wrapping::None),
            )
            .padding([4, 9])
            .style(theme::settings_text_action(color.is_default()))
            .on_press(Message::Look(Msg::Color(subject, PlanetColor::Auto))),
        );

        let mut actions = row![].spacing(8);
        if skin.picture.is_some() {
            actions = actions.push(text_action(
                tr("Trocar imagem…"),
                Msg::PickImage(subject),
                tokens,
            ));
        }
        actions = actions.push(text_action(
            tr("Voltar ao padrão"),
            Msg::Reset(subject),
            tokens,
        ));
        column![
            label(tr("Textura"), tokens),
            textures.wrap(),
            label(tr("Cor"), tokens),
            colors.wrap(),
        ]
        .push_maybe(self.look.error.as_ref().map(|why| {
            ui_text(why.clone(), tokens)
                .size(type_scale::META)
                .color(tokens.warning)
        }))
        .push(actions)
        .spacing(8)
        .into()
    }
}

/// The agent's name, short enough for a tile.
fn agent_name(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Claude => "Claude Code",
        AgentKind::Codex => "Codex",
        AgentKind::Agy => "Antigravity",
        AgentKind::Copilot => "Copilot",
        AgentKind::OpenCode => "OpenCode",
        AgentKind::Qwen => "Qwen Code",
    }
}

fn planet_preview<'a>(skin: &Skin, tokens: ThemeTokens) -> Element<'a, Message> {
    iced::widget::image(skin.image(tokens.is_light, true, PREVIEW))
        .width(Length::Fixed(PREVIEW))
        .height(Length::Fixed(PREVIEW))
        .into()
}

fn tile<'a>(
    preview: Element<'a, Message>,
    name: String,
    selected: bool,
    msg: Msg,
    tokens: ThemeTokens,
) -> Element<'a, Message> {
    button(
        column![
            preview,
            container(
                ui_text(name, tokens)
                    .size(type_scale::LABEL)
                    .color(if selected {
                        tokens.text_primary
                    } else {
                        tokens.text_secondary
                    })
                    .wrapping(Wrapping::None),
            )
            .center_x(Length::Fill)
            .clip(true),
        ]
        .spacing(5)
        .align_x(Alignment::Center)
        .width(Length::Fill),
    )
    .width(Length::Fixed(TILE))
    .padding([7, 5])
    .style(theme::choice_button(selected))
    .on_press(Message::Look(msg))
    .into()
}

fn segments<'a, T: Copy + PartialEq + 'static>(
    options: &'static [T],
    active: T,
    name: fn(T) -> &'static str,
    msg: impl Fn(T) -> Msg,
    tokens: ThemeTokens,
) -> Element<'a, Message> {
    let mut track = row![].spacing(2);
    for option in options {
        track = track.push(
            button(
                container(
                    ui_text(tr(name(*option)), tokens)
                        .size(type_scale::META)
                        .wrapping(Wrapping::None),
                )
                .center_x(Length::Shrink)
                .padding([0, 2]),
            )
            .padding([5, 10])
            .style(theme::settings_segment_button(active == *option))
            .on_press(Message::Look(msg(*option))),
        );
    }
    container(track)
        .padding(2)
        .style(theme::settings_segment_track)
        .into()
}

fn text_action<'a>(name: &'static str, msg: Msg, tokens: ThemeTokens) -> Element<'a, Message> {
    button(
        ui_text(name, tokens)
            .size(type_scale::META)
            .wrapping(Wrapping::None),
    )
    .padding([4, 9])
    .style(theme::settings_text_action(false))
    .on_press(Message::Look(msg))
    .into()
}

fn label<'a>(name: &'static str, tokens: ThemeTokens) -> Element<'a, Message> {
    ui_text(name, tokens)
        .size(type_scale::META)
        .font(tokens.font_medium())
        .color(tokens.text_primary)
        .into()
}

fn hint<'a>(value: &'static str, tokens: ThemeTokens) -> Element<'a, Message> {
    ui_text(value, tokens)
        .size(type_scale::META)
        .color(tokens.text_muted)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_has_english() {
        let labels = AgentShape::ALL
            .iter()
            .map(|v| v.label())
            .chain(ProjectShape::ALL.iter().map(|v| v.label()))
            .chain(ProviderPicture::ALL.iter().map(|v| v.label()))
            .chain(PlanetTexture::ALL.iter().map(|v| v.label()))
            .chain(PlanetColor::ALL.iter().map(|v| v.label()));
        for label in labels {
            assert!(crate::i18n::has_english(label), "{label}");
        }
    }

    #[test]
    fn a_picture_name_never_leaves_the_folder() {
        let dir = Path::new("/config/look-images");
        assert_eq!(
            picture_file(dir, "../../secret.png"),
            Some(dir.join("secret.png"))
        );
        assert_eq!(picture_file(dir, ".."), None);
    }

    #[test]
    fn a_chosen_image_is_copied_and_read_back() {
        let dir = std::env::temp_dir().join(format!("orbit-look-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("photo.png");
        image::RgbImage::from_pixel(640, 200, image::Rgb([10, 120, 200]))
            .save(&source)
            .unwrap();
        let picture = import_picture(&source, &dir.join("copies")).unwrap();
        std::fs::remove_file(&source).unwrap();
        let file = picture_file(&dir.join("copies"), &picture.name).unwrap();
        let (image, again) = read_picture(&file, picture.name.clone()).unwrap();
        assert_eq!((image.width(), image.height()), (256, 256));
        assert_eq!(*picture, again);

        std::fs::write(dir.join("text.png"), "not an image").unwrap();
        assert!(import_picture(&dir.join("text.png"), &dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn choices_show_are_saved_and_leave_no_file_behind() {
        let dir = std::env::temp_dir().join(format!("orbit-look-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let storage = OrbitStorage::new(dir.join("config"));
        let (mut app, _startup) = OrbitApp::with_storage(storage.clone());
        let project = Subject::Project(app.workspaces[0].id);
        let agent = Subject::Agent(AgentKind::Claude);

        // A texture picked while it would not show brings the planets back.
        let _ = app.handle_look(Msg::Projects(ProjectShape::Ball));
        let _ = app.handle_look(Msg::Texture(project, PlanetTexture::Ocean));
        assert_eq!(app.config.look.projects, ProjectShape::Planet);
        let _ = app.handle_look(Msg::Texture(agent, PlanetTexture::Ice));
        assert_eq!(app.config.look.agents, AgentShape::Planet);

        let photo = dir.join("photo.png");
        image::RgbImage::from_pixel(40, 40, image::Rgb([10, 120, 200]))
            .save(&photo)
            .unwrap();
        let files = || std::fs::read_dir(app_dir(&dir)).map_or(0, |d| d.count());
        for subject in [project, project, agent] {
            let picture = import_picture(&photo, &app.look_dir()).unwrap();
            let _ = app.handle_look(Msg::ImageReady(subject, Ok(picture)));
        }
        // The first picture of the project was replaced.
        assert_eq!(files(), 2);
        let saved = storage.load_config().look;
        assert_eq!(saved, app.config.look);
        assert_eq!(saved.images().count(), 2);

        let _ = app.handle_look(Msg::Reset(project));
        assert_eq!(files(), 1);
        app.drop_look_pictures();
        assert_eq!(files(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn app_dir(root: &Path) -> PathBuf {
        root.join("config").join(DIR)
    }
}

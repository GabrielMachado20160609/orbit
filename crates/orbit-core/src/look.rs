//! How projects and agents look: the planets of the Orbit map and the picture of each agent
//! (`[look]` in `config.toml`).
//!
//! Every choice is read leniently. A value this version does not know becomes the default, so a
//! file written by a newer Orbit never keeps the rest of the configuration from loading.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{AgentKind, WorkspaceId};

/// A choice saved as a short lowercase id, with a Portuguese label for the screen.
macro_rules! choice {
    ($(#[$doc:meta])* $name:ident { $($(#[$vdoc:meta])* $variant:ident = $id:literal, $label:literal;)+ }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
        pub enum $name { $($(#[$vdoc])* $variant,)+ }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            /// Value written to `config.toml`.
            pub fn id(self) -> &'static str {
                match self { $(Self::$variant => $id,)+ }
            }

            pub fn label(self) -> &'static str {
                match self { $(Self::$variant => $label,)+ }
            }

            /// An unknown value falls back to the default.
            pub fn from_id(raw: &str) -> Self {
                let raw = raw.trim();
                Self::ALL
                    .iter()
                    .copied()
                    .find(|value| value.id().eq_ignore_ascii_case(raw))
                    .unwrap_or_default()
            }

            pub fn is_default(&self) -> bool {
                *self == Self::default()
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.id())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                Ok(Self::from_id(&String::deserialize(deserializer)?))
            }
        }
    };
}

choice! {
    /// What an agent is on the Orbit map.
    AgentShape {
        /// A ball in the color of its state.
        #[default]
        Ball = "ball", "Bolinha";
        /// A small planet with the texture and color of its provider.
        Planet = "planet", "Planeta";
        /// The picture of its provider, the same one shown in the tabs.
        Provider = "provider", "Imagem do provider";
    }
}

choice! {
    /// What a project is on the Orbit map.
    ProjectShape {
        #[default]
        Planet = "planet", "Planeta";
        Ball = "ball", "Bolinha";
    }
}

choice! {
    /// The picture of an agent wherever Orbit shows it: tabs, cards, lists and the map.
    ProviderPicture {
        /// The provider's own mark.
        #[default]
        Official = "official", "Oficial";
        Planet = "planet", "Planeta";
        Ball = "ball", "Bolinha";
        /// A picture chosen by the user ([`ProviderLook::image`]).
        Image = "image", "Sua imagem";
    }
}

choice! {
    /// Ready-made surfaces, drawn in code by the app.
    PlanetTexture {
        /// Chosen by Orbit.
        #[default]
        Auto = "auto", "Automática";
        Bands = "bands", "Faixas";
        Rings = "rings", "Anéis";
        Storm = "storm", "Tempestade";
        Ocean = "ocean", "Oceano";
        Rocky = "rocky", "Crateras";
        Desert = "desert", "Dunas";
        Ice = "ice", "Gelo";
        Lava = "lava", "Vulcão";
        Smooth = "smooth", "Lisa";
        /// A picture chosen by the user, wrapped around the planet ([`PlanetLook::image`]).
        Image = "image", "Sua imagem";
    }
}

choice! {
    PlanetColor {
        /// The natural color of the texture or, without one, the color Orbit gives the project.
        #[default]
        Auto = "auto", "Automática";
        /// Follows the accent of the theme.
        Accent = "accent", "Destaque";
        Blue = "blue", "Azul";
        Cyan = "cyan", "Ciano";
        Moss = "moss", "Musgo";
        Sand = "sand", "Areia";
        Orange = "orange", "Laranja";
        Rust = "rust", "Ferrugem";
        Pink = "pink", "Rosa";
        Purple = "purple", "Roxo";
        Gray = "gray", "Cinza";
        Snow = "snow", "Neve";
    }
}

impl PlanetTexture {
    /// The color a texture has when the user picks no other.
    pub fn natural_color(self) -> PlanetColor {
        match self {
            Self::Auto | Self::Image => PlanetColor::Auto,
            Self::Bands => PlanetColor::Orange,
            Self::Rings => PlanetColor::Sand,
            Self::Storm => PlanetColor::Pink,
            Self::Ocean => PlanetColor::Blue,
            Self::Rocky => PlanetColor::Gray,
            Self::Desert => PlanetColor::Rust,
            Self::Ice => PlanetColor::Snow,
            Self::Lava => PlanetColor::Orange,
            Self::Smooth => PlanetColor::Accent,
        }
    }
}

/// The planet of a project.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanetLook {
    #[serde(skip_serializing_if = "PlanetTexture::is_default")]
    pub texture: PlanetTexture,
    #[serde(skip_serializing_if = "PlanetColor::is_default")]
    pub color: PlanetColor,
    /// File in Orbit's own pictures folder, never a path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

/// The picture of an agent and the planet it is when the map draws agents as planets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderLook {
    #[serde(skip_serializing_if = "ProviderPicture::is_default")]
    pub picture: ProviderPicture,
    #[serde(skip_serializing_if = "PlanetTexture::is_default")]
    pub texture: PlanetTexture,
    #[serde(skip_serializing_if = "PlanetColor::is_default")]
    pub color: PlanetColor,
    /// File in Orbit's own pictures folder, never a path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LookConfig {
    #[serde(skip_serializing_if = "AgentShape::is_default")]
    pub agents: AgentShape,
    #[serde(skip_serializing_if = "ProjectShape::is_default")]
    pub projects: ProjectShape,
    /// Stars behind the Orbit map.
    #[serde(skip_serializing_if = "is_true")]
    pub stars: bool,
    /// Planet of each project, by workspace id. Only the ones the user changed.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub project: BTreeMap<String, PlanetLook>,
    /// Look of each agent, by [`AgentKind::id`]. Only the ones the user changed.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub provider: BTreeMap<String, ProviderLook>,
}

fn is_true(value: &bool) -> bool {
    *value
}

impl Default for LookConfig {
    fn default() -> Self {
        Self {
            agents: AgentShape::default(),
            projects: ProjectShape::default(),
            stars: true,
            project: BTreeMap::new(),
            provider: BTreeMap::new(),
        }
    }
}

impl LookConfig {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn planet_of(&self, id: WorkspaceId) -> PlanetLook {
        self.project
            .get(&id.to_string())
            .cloned()
            .unwrap_or_default()
    }

    pub fn provider_of(&self, kind: AgentKind) -> ProviderLook {
        self.provider.get(kind.id()).cloned().unwrap_or_default()
    }

    /// A look back at its default leaves the file.
    pub fn set_planet(&mut self, id: WorkspaceId, look: PlanetLook) {
        set(&mut self.project, id.to_string(), look);
    }

    pub fn set_provider(&mut self, kind: AgentKind, look: ProviderLook) {
        set(&mut self.provider, kind.id().to_string(), look);
    }

    /// Every picture file in use.
    pub fn images(&self) -> impl Iterator<Item = &str> {
        let projects = self.project.values().filter_map(|l| l.image.as_deref());
        let providers = self.provider.values().filter_map(|l| l.image.as_deref());
        projects.chain(providers)
    }
}

fn set<T: Default + PartialEq>(map: &mut BTreeMap<String, T>, key: String, look: T) {
    if look == T::default() {
        map.remove(&key);
    } else {
        map.insert(key, look);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppConfig;

    #[test]
    fn looks_survive_the_config_file() {
        let id = WorkspaceId::new_v4();
        let mut config = AppConfig::default();
        config.look.agents = AgentShape::Provider;
        config.look.stars = false;
        config.look.set_planet(
            id,
            PlanetLook {
                texture: PlanetTexture::Lava,
                color: PlanetColor::Purple,
                image: None,
            },
        );
        config.look.set_provider(
            AgentKind::Claude,
            ProviderLook {
                picture: ProviderPicture::Image,
                image: Some("claude.png".to_string()),
                ..ProviderLook::default()
            },
        );
        let text = toml::to_string_pretty(&config).unwrap();
        let read: AppConfig = toml::from_str(&text).unwrap();
        assert_eq!(read.look, config.look);
        assert_eq!(read.look.planet_of(id).texture, PlanetTexture::Lava);
        assert_eq!(read.look.images().collect::<Vec<_>>(), ["claude.png"]);
    }

    #[test]
    fn the_default_look_stays_out_of_the_file() {
        let mut config = AppConfig::default();
        config
            .look
            .set_planet(WorkspaceId::new_v4(), PlanetLook::default());
        config
            .look
            .set_provider(AgentKind::Codex, ProviderLook::default());
        assert!(config.look.is_default());
        let text = toml::to_string_pretty(&config).unwrap();
        assert!(!text.contains("look"), "{text}");
    }

    #[test]
    fn unknown_values_fall_back_and_keep_the_rest() {
        let read: AppConfig = toml::from_str(
            "font_size = 15.0\n[look]\nagents = \"comet\"\nprojects = \"ball\"\n\
             [look.provider.claude]\npicture = \"hologram\"\ntexture = \"ocean\"\n",
        )
        .unwrap();
        assert_eq!(read.font_size, 15.0);
        assert_eq!(read.look.agents, AgentShape::Ball);
        assert_eq!(read.look.projects, ProjectShape::Ball);
        assert!(read.look.stars);
        let claude = read.look.provider_of(AgentKind::Claude);
        assert_eq!(claude.picture, ProviderPicture::Official);
        assert_eq!(claude.texture, PlanetTexture::Ocean);
    }

    #[test]
    fn ids_are_unique_and_read_back() {
        for (i, texture) in PlanetTexture::ALL.iter().enumerate() {
            assert_eq!(PlanetTexture::from_id(texture.id()), *texture);
            assert!(PlanetTexture::ALL[..i]
                .iter()
                .all(|t| t.id() != texture.id()));
        }
        for color in PlanetColor::ALL {
            assert_eq!(PlanetColor::from_id(color.id()), *color);
        }
    }
}

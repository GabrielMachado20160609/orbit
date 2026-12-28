//! Interface language: the preference saved in `config.toml` and system language detection.

use serde::{Deserialize, Serialize};

/// Language the interface is shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Portuguese,
    English,
}

impl Language {
    pub const ALL: [Self; 2] = [Self::Portuguese, Self::English];

    /// The language's name written in that language, as shown in the picker.
    pub fn native_name(self) -> &'static str {
        match self {
            Self::Portuguese => "Português",
            Self::English => "English",
        }
    }

    /// Language of a locale tag (`pt_BR.UTF-8`, `en-US`, `pt`).
    ///
    /// Portuguese for `pt*`; any other known locale uses English, the closest common
    /// language. `None` when the tag is empty or is `C`/`POSIX`.
    pub fn from_locale(locale: &str) -> Option<Self> {
        let tag = locale.trim();
        let lang = tag
            .split(['_', '-', '.', '@'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match lang.as_str() {
            "" | "c" | "posix" => None,
            "pt" => Some(Self::Portuguese),
            _ => Some(Self::English),
        }
    }
}

/// Language preference in `config.toml` (`language = "system" | "pt" | "en"`).
///
/// An unknown value (from a future version, for example) becomes `system` instead of
/// preventing the rest of the configuration from being read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UiLanguage {
    /// Follows the system language; English when it cannot be detected.
    #[default]
    System,
    Portuguese,
    English,
}

impl Serialize for UiLanguage {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.config_value())
    }
}

impl<'de> Deserialize<'de> for UiLanguage {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Ok(Self::from_config_value(&raw))
    }
}

impl UiLanguage {
    pub const ALL: [Self; 3] = [Self::System, Self::Portuguese, Self::English];

    pub fn is_default(&self) -> bool {
        *self == Self::System
    }

    /// Value written to `config.toml`.
    pub fn config_value(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Portuguese => "pt",
            Self::English => "en",
        }
    }

    /// Reads the `config.toml` value, also accepting tags such as `pt-BR` or `en_US`.
    pub fn from_config_value(raw: &str) -> Self {
        let value = raw.trim();
        if value.eq_ignore_ascii_case("system") {
            return Self::System;
        }
        match Language::from_locale(value) {
            Some(Language::Portuguese) => Self::Portuguese,
            Some(Language::English) if value.to_ascii_lowercase().starts_with("en") => {
                Self::English
            }
            _ => Self::System,
        }
    }

    /// Effective language, given the detected system language (`system_locale`).
    pub fn resolve(self, system_locale: Option<&str>) -> Language {
        match self {
            Self::Portuguese => Language::Portuguese,
            Self::English => Language::English,
            Self::System => system_locale
                .and_then(Language::from_locale)
                .unwrap_or(Language::English),
        }
    }
}

/// Locale of the system interface, when it can be found.
pub fn system_locale() -> Option<String> {
    detect_system_locale().filter(|locale| !locale.trim().is_empty())
}

/// First locale set among the standard POSIX variables, in priority order.
pub fn locale_from_env(get: impl Fn(&str) -> Option<String>) -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"]
        .into_iter()
        .filter_map(&get)
        .map(|value| {
            // LANGUAGE accepts a list ("pt_BR:en"); the first one wins.
            value.split(':').next().unwrap_or_default().to_string()
        })
        .find(|value| Language::from_locale(value).is_some())
}

#[cfg(windows)]
fn detect_system_locale() -> Option<String> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let subkey: Vec<u16> = "Control Panel\\International\0".encode_utf16().collect();
    let value: Vec<u16> = "LocaleName\0".encode_utf16().collect();
    let mut buf = [0u16; 85];
    let mut size: u32 = std::mem::size_of_val(&buf) as u32;
    // SAFETY: the pointers refer to live locals of the stated size; read only.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != 0 {
        return locale_from_env(|name| std::env::var(name).ok());
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

#[cfg(target_os = "macos")]
fn detect_system_locale() -> Option<String> {
    if let Some(locale) = locale_from_env(|name| std::env::var(name).ok()) {
        return Some(locale);
    }
    let out = std::process::Command::new("defaults")
        .args(["read", "-g", "AppleLocale"])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn detect_system_locale() -> Option<String> {
    locale_from_env(|name| std::env::var(name).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_tags_map_to_portuguese_english_or_nothing() {
        assert_eq!(
            Language::from_locale("pt_BR.UTF-8"),
            Some(Language::Portuguese)
        );
        assert_eq!(Language::from_locale("pt-PT"), Some(Language::Portuguese));
        assert_eq!(Language::from_locale("PT"), Some(Language::Portuguese));
        assert_eq!(
            Language::from_locale("en_US.UTF-8"),
            Some(Language::English)
        );
        assert_eq!(Language::from_locale("en-GB"), Some(Language::English));
        assert_eq!(Language::from_locale("de_DE@euro"), Some(Language::English));
        assert_eq!(Language::from_locale("C"), None);
        assert_eq!(Language::from_locale("POSIX"), None);
        assert_eq!(Language::from_locale("C.UTF-8"), None);
        assert_eq!(Language::from_locale("  "), None);
    }

    #[test]
    fn preference_resolves_against_the_system_locale() {
        assert_eq!(
            UiLanguage::Portuguese.resolve(Some("en_US")),
            Language::Portuguese
        );
        assert_eq!(
            UiLanguage::English.resolve(Some("pt_BR")),
            Language::English
        );
        assert_eq!(UiLanguage::System.resolve(Some("en_US")), Language::English);
        assert_eq!(
            UiLanguage::System.resolve(Some("pt_BR")),
            Language::Portuguese
        );
        // Without a detectable language, fall back to English.
        for locale in [None, Some("C"), Some("POSIX"), Some("C.UTF-8")] {
            assert_eq!(UiLanguage::System.resolve(locale), Language::English);
        }
        // An explicit choice does not depend on detection.
        assert_eq!(UiLanguage::Portuguese.resolve(None), Language::Portuguese);
    }

    #[test]
    fn env_lookup_follows_posix_priority_and_skips_c_locale() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert_eq!(
            locale_from_env(env(&[("LANG", "pt_BR.UTF-8"), ("LC_ALL", "en_US.UTF-8")])),
            Some("en_US.UTF-8".to_string())
        );
        assert_eq!(
            locale_from_env(env(&[("LC_ALL", "C"), ("LANG", "pt_BR.UTF-8")])),
            Some("pt_BR.UTF-8".to_string())
        );
        assert_eq!(
            locale_from_env(env(&[("LANGUAGE", "pt_BR:en")])),
            Some("pt_BR".to_string())
        );
        assert_eq!(locale_from_env(env(&[])), None);
    }

    #[test]
    fn app_config_language_is_optional_and_omitted_when_following_the_system() {
        let old: crate::AppConfig = toml::from_str(
            "font_family = \"JetBrains Mono\"\nfont_size = 14.0\ntheme = \"orbit-dark\"\n",
        )
        .expect("config without a language");
        assert_eq!(old.language, UiLanguage::System);
        let text = toml::to_string(&crate::AppConfig::default()).unwrap();
        assert!(!text.contains("language"), "{text}");

        let english = crate::AppConfig {
            language: UiLanguage::English,
            ..crate::AppConfig::default()
        };
        let text = toml::to_string(&english).unwrap();
        assert!(text.contains("language = \"en\""), "{text}");
        let back: crate::AppConfig = toml::from_str(&text).unwrap();
        assert_eq!(back.language, UiLanguage::English);
        // An unknown value from a future version must not prevent reading the rest.
        let unknown = toml::from_str::<crate::AppConfig>(
            "font_family = \"JetBrains Mono\"\nfont_size = 14.0\ntheme = \"orbit-dark\"\nlanguage = \"fr\"\n",
        );
        assert_eq!(
            unknown.expect("unknown language").language,
            UiLanguage::System
        );
        assert_eq!(
            UiLanguage::from_config_value(" pt-BR "),
            UiLanguage::Portuguese
        );
        assert_eq!(UiLanguage::from_config_value("en_US"), UiLanguage::English);
        assert_eq!(UiLanguage::from_config_value("SYSTEM"), UiLanguage::System);
    }

    #[test]
    fn preference_round_trips_through_toml_values() {
        #[derive(Serialize, Deserialize)]
        struct Wrap {
            language: UiLanguage,
        }
        for (pref, raw) in [
            (UiLanguage::System, "system"),
            (UiLanguage::Portuguese, "pt"),
            (UiLanguage::English, "en"),
        ] {
            let text = toml::to_string(&Wrap { language: pref }).unwrap();
            assert_eq!(text.trim(), format!("language = \"{raw}\""));
            let back: Wrap = toml::from_str(&text).unwrap();
            assert_eq!(back.language, pref);
        }
    }
}

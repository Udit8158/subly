//! What the user can choose, saved between launches.

use std::fs;

use serde::{Deserialize, Serialize};

use crate::models::ModelId;
use crate::paths;

/// Which OpenAI model translates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Translator {
    #[default]
    Best,
    Budget,
}

pub struct TranslatorSpec {
    pub id: Translator,
    pub name: &'static str,
    pub tagline: &'static str,
    /// Tried in order, so a retired model doesn't break the app.
    pub models: &'static [TranslationModel],
}

pub struct TranslationModel {
    pub api_name: &'static str,
    /// Lowest reasoning effort the model accepts.
    pub effort: &'static str,
    /// USD per million tokens.
    pub input_price: f64,
    pub output_price: f64,
}

static TRANSLATORS: [TranslatorSpec; 2] = [
    TranslatorSpec {
        id: Translator::Best,
        name: "Best",
        tagline: "The most natural English. Roughly 25¢ per hour of talking.",
        models: &[
            TranslationModel {
                api_name: "gpt-6.2-sol",
                effort: "low",
                input_price: 2.0,
                output_price: 10.0,
            },
            TranslationModel {
                api_name: "gpt-6-luna",
                effort: "low",
                input_price: 0.10,
                output_price: 0.50,
            },
        ],
    },
    TranslatorSpec {
        id: Translator::Budget,
        name: "Budget",
        tagline: "Good English for about 2¢ per hour of talking.",
        models: &[
            TranslationModel {
                api_name: "gpt-6-luna",
                effort: "low",
                input_price: 0.10,
                output_price: 0.50,
            },
            TranslationModel {
                api_name: "gpt-6.2-sol",
                effort: "low",
                input_price: 2.0,
                output_price: 10.0,
            },
        ],
    },
];

pub fn translators() -> &'static [TranslatorSpec] {
    &TRANSLATORS
}

impl Translator {
    pub fn spec(self) -> &'static TranslatorSpec {
        TRANSLATORS.iter().find(|t| t.id == self).expect("every Translator is listed")
    }
}

/// How long each chunk should be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChunkLength {
    /// 2–8 minutes depending on the length of the video.
    #[default]
    Auto,
    Minutes(u16),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// `None` until the user has picked one during setup.
    pub model: Option<ModelId>,
    pub translator: Translator,
    /// Also save the Japanese lines as `<video>.ja.srt`.
    pub save_japanese: bool,
    /// Keep sighs, moans and other sounds that aren't words.
    pub keep_sounds: bool,
    pub chunk_length: ChunkLength,
    /// How large the app draws itself, in percent.
    pub zoom: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            model: None,
            translator: Translator::Best,
            save_japanese: false,
            keep_sounds: false,
            chunk_length: ChunkLength::Auto,
            zoom: 100,
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        fs::read_to_string(paths::settings_file())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        fs::create_dir_all(paths::data_dir())?;
        fs::write(paths::settings_file(), serde_json::to_string_pretty(self)?)
    }
}

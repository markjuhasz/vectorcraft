//! Style presets for AI Edit: short style phrases added after the user's instruction, with wording
//! per model where its prompting advice differs. They are data (`styles.json`, built in), so the
//! list can grow without code.

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::{Error, Result};

const STYLES: &str = include_str!("../styles.json");

/// One style preset.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Style {
    pub id: String,
    pub label: String,
    /// The phrase for any model.
    pub prompt: String,
    /// Model id → its own phrase.
    #[serde(default)]
    pub models: Map<String, Value>,
}

impl Style {
    /// The phrase for `model`: its own wording, else the shared one.
    pub fn prompt_for(&self, model: &str) -> &str {
        self.models.get(model).and_then(Value::as_str).unwrap_or(&self.prompt)
    }
}

#[derive(Deserialize)]
struct File {
    styles: Vec<Style>,
}

/// The built-in style presets, in the order they are offered.
pub fn styles() -> Vec<Style> {
    serde_json::from_str::<File>(STYLES).map(|f| f.styles).unwrap_or_default()
}

/// The phrases of style presets `ids` for `model`, joined; an unknown id is an error.
pub fn phrase(ids: &[String], model: &str) -> Result<String> {
    let all = styles();
    let mut out = vec![];
    for id in ids {
        let s = all.iter().find(|s| &s.id == id).ok_or_else(|| {
            let known: Vec<&str> = all.iter().map(|s| s.id.as_str()).collect();
            Error::Invalid(format!("no style preset `{id}`; presets: {}", known.join(", ")))
        })?;
        out.push(s.prompt_for(model).to_string());
    }
    Ok(out.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_styles_load_with_unique_ids_and_per_model_wording() {
        let all = styles();
        assert!(all.len() >= 5, "{all:?}");
        let mut ids: Vec<&str> = all.iter().map(|s| s.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all.len(), "ids are unique");
        let flat = all.iter().find(|s| s.id == "flat_vector").unwrap();
        assert_ne!(flat.prompt_for("ideogram_4_6"), flat.prompt_for("krea_2_turbo"), "Ideogram has its own wording");
        assert!(phrase(&["nope".into()], "krea_2_turbo").is_err());
    }
}

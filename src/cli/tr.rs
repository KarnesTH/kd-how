use lingua_i18n_rs::prelude::*;

pub struct Tr;

impl Tr {
    /// Returns the translation of the key in the active language, the key itself when missing.
    pub fn get(key: &str) -> String {
        Self::with(key, &[])
    }

    /// Returns the translation with `{{name}}` placeholders replaced, the key itself when
    /// missing.
    pub fn with(key: &str, params: &[(&str, &str)]) -> String {
        Lingua::t(key, params).unwrap_or_else(|_| key.to_string())
    }
}

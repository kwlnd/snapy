//! Interface language. Each Russian string sits next to its English twin, so
//! they never drift apart: `t("Сохранить", "Save")` for plain text,
//! `tr!("Снимок {n}", "Capture {n}")` in place of `format!`.
//!
//! Other languages come from translation files, `lang/<code>.toml`, built
//! into the exe (`build.rs` picks up every file there). The English text is
//! the key: `"Save" = "Speichern"`; a missing or empty translation shows the
//! English one. `lang/README.md` explains how to make a file.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicPtr, AtomicU8, Ordering};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use windows::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};

/// The translation files built into the exe: (code, file contents).
const FILES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/lang_files.rs"));

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    /// The Windows interface language when snapy has it, else English.
    #[default]
    Auto,
    Ru,
    En,
    /// A translation file, by its index in [`files`].
    File(usize),
}

impl Language {
    fn code(self) -> &'static str {
        match self {
            Language::Auto => "auto",
            Language::Ru => "ru",
            Language::En => "en",
            Language::File(i) => FILES[i].0,
        }
    }

    fn from_code(code: &str) -> Self {
        match code {
            "ru" => Language::Ru,
            "en" => Language::En,
            other => FILES.iter().position(|(c, _)| *c == other).map_or(Language::Auto, Language::File),
        }
    }

    /// Every choice for the settings: auto, Russian, English, then the files.
    pub fn all() -> Vec<Language> {
        [Language::Auto, Language::Ru, Language::En].into_iter().chain((0..FILES.len()).map(Language::File)).collect()
    }

    /// The language's own name; `Auto` has none.
    pub fn name(self) -> &'static str {
        match self {
            Language::Auto => "",
            Language::Ru => "Русский",
            Language::En => "English",
            Language::File(i) => files()[i].name,
        }
    }
}

impl Serialize for Language {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.code())
    }
}

impl<'de> Deserialize<'de> for Language {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // A file that is no longer built in falls back to auto.
        Ok(Language::from_code(&String::deserialize(d)?))
    }
}

/// A parsed translation file.
pub struct File {
    pub name: &'static str,
    pub strings: HashMap<String, String>,
}

/// Parses a translation file: `[meta] name`, `[strings] "English" = "Translation"`.
pub fn parse(source: &str) -> Result<(String, HashMap<String, String>), String> {
    let table: toml::Table = source.parse().map_err(|e| format!("{e}"))?;
    let name = table.get("meta").and_then(|m| m.get("name")).and_then(|n| n.as_str()).unwrap_or_default().to_string();
    let mut strings = HashMap::new();
    if let Some(list) = table.get("strings").and_then(|s| s.as_table()) {
        for (key, value) in list {
            let value = value.as_str().ok_or_else(|| format!("\"{key}\" is not text"))?;
            if !value.is_empty() {
                strings.insert(key.clone(), value.to_string());
            }
        }
    }
    Ok((name, strings))
}

/// The built-in translation files, parsed once.
pub fn files() -> &'static [File] {
    static PARSED: OnceLock<Vec<File>> = OnceLock::new();
    PARSED.get_or_init(|| {
        FILES
            .iter()
            .map(|(code, source)| {
                let (name, strings) = parse(source).unwrap_or_else(|e| {
                    log::error!("lang/{code}.toml: {e}");
                    Default::default()
                });
                let name: &'static str = Box::leak(if name.is_empty() { code.to_string() } else { name }.into_boxed_str());
                File { name, strings }
            })
            .collect()
    })
}

const RU: u8 = 0;
const EN: u8 = 1;
const FILE: u8 = 2;
static MODE: AtomicU8 = AtomicU8::new(RU);
static TABLE: AtomicPtr<HashMap<String, String>> = AtomicPtr::new(std::ptr::null_mut());

pub fn set(language: Language) {
    let resolved = match language {
        Language::Auto => match system_code().as_deref() {
            Some("ru") => Language::Ru,
            Some(code) => Language::from_code(code),
            None => Language::En,
        },
        other => other,
    };
    match resolved {
        Language::Ru => MODE.store(RU, Ordering::Relaxed),
        Language::File(i) => {
            // The files live as long as the process, so the pointer stays valid.
            TABLE.store(&files()[i].strings as *const _ as *mut _, Ordering::Release);
            MODE.store(FILE, Ordering::Release);
        }
        Language::En | Language::Auto => MODE.store(EN, Ordering::Relaxed),
    }
}

/// Not Russian: English, or a translation that falls back to English.
pub fn en() -> bool {
    MODE.load(Ordering::Relaxed) != RU
}

/// The current translation file's strings, when one is in use.
pub fn table() -> Option<&'static HashMap<String, String>> {
    if MODE.load(Ordering::Acquire) != FILE {
        return None;
    }
    // SAFETY: only ever set to a map inside `files()`, which is never freed.
    unsafe { TABLE.load(Ordering::Acquire).as_ref() }
}

pub fn t(ru: &'static str, en: &'static str) -> &'static str {
    match table() {
        Some(table) => table.get(en).map_or(en, |s| s.as_str()),
        None if self::en() => en,
        None => ru,
    }
}

/// Fills a translated template: each placeholder (`{err:#}`, `{}`) takes the
/// value formatted for the same placeholder of the English text, in order.
pub fn fill(template: &str, values: &[(&str, String)]) -> String {
    let mut used = vec![false; values.len()];
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push_str(&tail[..1]);
            rest = &tail[2..];
        } else if let (true, Some(end)) = (tail.starts_with('{'), tail.find('}')) {
            let placeholder = &tail[..=end];
            match (0..values.len()).find(|&k| !used[k] && values[k].0 == placeholder) {
                Some(k) => {
                    used[k] = true;
                    out.push_str(&values[k].1);
                }
                None => out.push_str(placeholder),
            }
            rest = &tail[end + 1..];
        } else {
            out.push_str(&tail[..1]);
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// The Windows interface language as a code: "ru", "de", "pt"…
fn system_code() -> Option<String> {
    let mut name = [0u16; 85];
    // SAFETY: a local buffer of LOCALE_NAME_MAX_LENGTH characters.
    let len = unsafe { LCIDToLocaleName(u32::from(GetUserDefaultUILanguage()), Some(&mut name), 0) };
    if len <= 1 {
        return None;
    }
    let locale = String::from_utf16_lossy(&name[..len as usize - 1]);
    Some(locale.split('-').next()?.to_lowercase())
}


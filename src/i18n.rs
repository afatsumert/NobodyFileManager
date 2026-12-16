use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io, path::Path,
    sync::{OnceLock, atomic::{AtomicBool, Ordering}},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Language {
    #[default]
    Turkish,
    English,
}

impl Language {
    pub fn code(self) -> &'static str {
        match self { Self::Turkish => "tr", Self::English => "en" }
    }

    pub fn from_code(code: &str) -> Self {
        if code == "en" { Self::English } else { Self::Turkish }
    }
}

const TURKISH: &str = include_str!("../locales/tr.json");
const ENGLISH: &str = include_str!("../locales/en.json");
static USE_ENGLISH: AtomicBool = AtomicBool::new(false);
type Catalog = BTreeMap<String, String>;
static OVERRIDES: OnceLock<[Catalog; 2]> = OnceLock::new();

pub fn set_language(language: Language) {
    USE_ENGLISH.store(language == Language::English, Ordering::Relaxed);
}

fn catalog(english: bool) -> &'static Catalog {
    static TR: OnceLock<Catalog> = OnceLock::new();
    static EN: OnceLock<Catalog> = OnceLock::new();
    let (catalog, source) = if english { (&EN, ENGLISH) } else { (&TR, TURKISH) };
    catalog.get_or_init(|| serde_json::from_str(source).expect("invalid translation catalog"))
}

pub fn load_overrides(settings: &Path) -> io::Result<()> {
    let mut catalogs = [Catalog::new(), Catalog::new()];
    let mut first_error = None;
    for (index, language) in [Language::Turkish, Language::English].into_iter().enumerate() {
        let path = settings.join("locales").join(format!("{}.json", language.code()));
        match fs::read(path) {
            Ok(data) => match serde_json::from_slice::<Catalog>(&data) {
                Ok(mut overrides) => {
                    let original = catalog(index == 1);
                    overrides.retain(|key, value| {
                        !value.trim().is_empty() && original.get(key)
                            .is_some_and(|message| fields(message) == fields(value))
                    });
                    catalogs[index] = overrides;
                }
                Err(error) => { first_error.get_or_insert_with(|| io::Error::from(error)); }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {},
            Err(error) => { first_error.get_or_insert(error); }
        }
    }
    let _ = OVERRIDES.set(catalogs);
    first_error.map_or(Ok(()), Err)
}

fn fields(template: &str) -> BTreeSet<&str> {
    template.split('{').skip(1).filter_map(|rest| rest.split_once('}').map(|(key, _)| key)).collect()
}

pub fn text(key: &str) -> &str {
    text_for(uses_english(), key)
}

fn text_for(english: bool, key: &str) -> &str {
    OVERRIDES.get().and_then(|catalogs| catalogs[usize::from(english)].get(key))
        .or_else(|| catalog(english).get(key))
        .or_else(|| catalog(false).get(key)).map_or(key, String::as_str)
}

pub fn uses_english() -> bool {
    USE_ENGLISH.load(Ordering::Relaxed)
}

pub fn interpolate(key: &str, values: &[(&str, String)]) -> String {
    let mut remaining = text(key);
    let mut output = String::with_capacity(remaining.len());
    while let Some((prefix, after_open)) = remaining.split_once('{') {
        output.push_str(prefix);
        let Some((name, after_close)) = after_open.split_once('}') else {
            output.push('{');
            remaining = after_open;
            break;
        };
        if let Some((_, value)) = values.iter().find(|(field, _)| *field == name) {
            output.push_str(value);
        } else {
            output.push('{');
            output.push_str(name);
            output.push('}');
        }
        remaining = after_close;
    }
    output.push_str(remaining);
    output
}

pub fn python_messages() -> BTreeMap<&'static str, &'static str> {
    catalog(false).keys().filter(|key| key.starts_with("python_ftp_")).map(|key| (key.as_str(), text(key))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogs_have_identical_keys_and_format_fields() {
        let tr = catalog(false);
        let en = catalog(true);
        assert_eq!(tr.keys().collect::<Vec<_>>(), en.keys().collect::<Vec<_>>());
        for (key, turkish) in tr {
            let english = &en[key];
            assert!(!turkish.is_empty() && !english.is_empty(), "{key} is empty");
            assert_eq!(fields(turkish), fields(english), "{key} has inconsistent placeholders");
        }
    }
    #[test]
    fn both_languages_resolve_ui_text_and_ftp_messages() {
        for (key, turkish, english) in [
            ("settings", "Ayarlar", "Settings"),
            ("open_in_web_tab", "Web sekmesinde aç", "Open in web tab"),
            ("python_ftp_unknown_operation", "Bilinmeyen FTP işlemi.", "Unknown FTP operation."),
        ] {
            assert_eq!(text_for(false, key), turkish);
            assert_eq!(text_for(true, key), english);
        }
    }

    #[test]
    fn app_translation_calls_reference_catalog_keys() {
        fn verify(directory: &Path) {
            for entry in fs::read_dir(directory).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if path.is_dir() { verify(&path); continue; }
                if path.file_name().is_some_and(|name| name == "i18n.rs") { continue; }
                if !path.extension().is_some_and(|ext| ext == "rs" || ext == "py") { continue; }
                let source = fs::read_to_string(&path).unwrap();
                for marker in ["tr(\"", "trf(\"", "i18n::text(\"", "i18n::interpolate(\"", "message_text(\""] {
                    for (idx, _) in source.match_indices(marker) {
                        // push_str("...") gibi başka tanımlayıcıların sonundaki eşleşmeleri atla
                        if idx > 0
                            && source[..idx]
                                .chars()
                                .next_back()
                                .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
                        {
                            continue;
                        }
                        let rest = &source[idx + marker.len()..];
                        let key = rest.split('"').next().unwrap();
                        assert!(catalog(false).contains_key(key), "{}: missing key {key}", path.display());
                    }
                }
            }
        }
        verify(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").as_path());
    }

}

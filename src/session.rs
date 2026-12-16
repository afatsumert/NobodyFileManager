use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

const SESSION_FILE: &str = "last-session.json";

// Bölünmüş görünüm yönünü kalıcı oturum dosyasında saklar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedSplitDirection {
    Horizontal,
    Vertical,
}

// Bölünmüş görünümde hangi bölmenin etkin olduğunu kalıcı oturum dosyasında saklar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedActivePane {
    Primary,
    Secondary,
}

// Tek bir sekme bölmesinin kaydedilmiş konumunu veya sayfasını temsil eder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedPane {
    Computer,
    Local {
        path: PathBuf,
    },
    Web {
        url: String,
        #[serde(default)]
        title: String,
    },
    Ftp {
        server: String,
        #[serde(default)]
        path: Option<String>,
    },
    Archive {
        archive_path: PathBuf,
    },
}

// Bölünmüş bir sekmedeki ikincil bölme yapılandırmasını saklar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedSplit {
    pub secondary: SavedPane,
    pub direction: SavedSplitDirection,
    pub ratio: f32,
    pub active: SavedActivePane,
}

// Kapatılan penceredeki tek bir sekmeyi birincil ve varsa ikincil bölmesiyle tutar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    pub primary: SavedPane,
    pub split: Option<SavedSplit>,
}

// Son kapatılan pencerenin tüm sekmelerini ve etkin sekme sırasını temsil eder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedSession {
    pub tabs: Vec<SavedTab>,
    pub active: usize,
}

impl SavedPane {
    // Oturum geri yükleme penceresinde bölme için okunabilir kısa etiket üretir.
    pub fn display_label(&self) -> String {
        match self {
            Self::Computer => crate::i18n::text("this_pc").into(),
            Self::Local { path } => crate::folder_name(path),
            Self::Web { url, title } => {
                if title.trim().is_empty() {
                    url.clone()
                } else {
                    title.clone()
                }
            }
            Self::Ftp { server, path } => match path.as_deref().map(str::trim) {
                Some(remote) if !remote.is_empty() && remote != "/" => {
                    format!("FTP: {server} ({remote})")
                }
                _ => format!("FTP: {server}"),
            },
            Self::Archive { archive_path } => crate::folder_name(archive_path),
        }
    }
}

impl SavedTab {
    // Tek veya bölünmüş sekme için oturum özeti başlığı üretir.
    pub fn display_label(&self) -> String {
        if let Some(split) = &self.split {
            format!("{} | {}", self.primary.display_label(), split.secondary.display_label())
        } else {
            self.primary.display_label()
        }
    }
}

impl SavedSession {
    // Kaydedilmiş son oturumu ayarlar klasöründen okur; dosya yoksa veya boşsa None döner.
    pub fn read(directory: &Path) -> io::Result<Option<Self>> {
        let bytes = match fs::read(directory.join(SESSION_FILE)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut session: Self = serde_json::from_slice(&bytes)?;
        if session.tabs.is_empty() {
            return Ok(None);
        }
        session.active = session.active.min(session.tabs.len() - 1);
        Ok(Some(session))
    }

    // Açık sekmeleri ayarlar klasöründeki oturum dosyasına atomik olarak yazar.
    pub fn save(&self, directory: &Path) -> io::Result<()> {
        if self.tabs.is_empty() {
            Self::clear(directory);
            return Ok(());
        }
        fs::create_dir_all(directory)?;
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer_pretty(temporary.as_file_mut(), self)?;
        temporary.write_all(b"\n")?;
        temporary.as_file().sync_all()?;
        temporary
            .persist(directory.join(SESSION_FILE))
            .map_err(|error| error.error)?;
        Ok(())
    }

    // Kaydedilmiş son oturum dosyasını siler.
    pub fn clear(directory: &Path) {
        let _ = fs::remove_file(directory.join(SESSION_FILE));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_roundtrips_local_web_ftp_archive_and_split_tabs() {
        let directory = tempfile::tempdir().unwrap();
        assert_eq!(SavedSession::read(directory.path()).unwrap(), None);

        let session = SavedSession {
            tabs: vec![
                SavedTab {
                    primary: SavedPane::Local {
                        path: directory.path().join("sample-folder"),
                    },
                    split: Some(SavedSplit {
                        secondary: SavedPane::Web {
                            url: "https://example.invalid/".to_owned(),
                            title: "Example page".to_owned(),
                        },
                        direction: SavedSplitDirection::Horizontal,
                        ratio: 0.45,
                        active: SavedActivePane::Secondary,
                    }),
                },
                SavedTab {
                    primary: SavedPane::Ftp {
                        server: "fixture.example.invalid".to_owned(),
                        path: Some("/sample-folder".to_owned()),
                    },
                    split: None,
                },
                SavedTab {
                    primary: SavedPane::Archive {
                        archive_path: directory.path().join("sample.zip"),
                    },
                    split: None,
                },
            ],
            active: 99,
        };

        session.save(directory.path()).unwrap();
        let loaded = SavedSession::read(directory.path()).unwrap().unwrap();
        assert_eq!(loaded.tabs, session.tabs);
        assert_eq!(loaded.active, 2);

        SavedSession::clear(directory.path());
        assert_eq!(SavedSession::read(directory.path()).unwrap(), None);
    }

    #[test]
    fn session_display_labels_combine_split_panes() {
        let tab = SavedTab {
            primary: SavedPane::Local {
                path: PathBuf::from("sample-folder"),
            },
            split: Some(SavedSplit {
                secondary: SavedPane::Ftp {
                    server: "fixture.example.invalid".to_owned(),
                    path: Some("/".to_owned()),
                },
                direction: SavedSplitDirection::Vertical,
                ratio: 0.5,
                active: SavedActivePane::Primary,
            }),
        };
        assert_eq!(tab.display_label(), "sample-folder | FTP: fixture.example.invalid");
    }
}

use crate::i18n::{text as tr, interpolate as trf};
use crate::{glass, theme};
use eframe::egui::{self, Align, Id, Layout, RichText, TextEdit, vec2};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path, ptr::{null, null_mut}};
use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
}};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub tls: bool,
    #[serde(default)]
    pub allow_invalid_cert: bool,
    pub initial: String,
    #[serde(default)]
    pub web_url: String,
    #[serde(default)]
    pub web_root: String,
    #[serde(default)]
    pub bookmarks: Vec<String>,
    #[serde(default)]
    protected: Vec<u8>,
}

impl Profile {
    pub fn endpoint(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        format!("{}://{host}:{}", if self.tls { "ftpes" } else { "ftp" }, self.port)
    }

    pub fn file_web_url(&self, ftp_path: &str, directory: bool) -> io::Result<String> {
        let invalid = || io::Error::other(tr("the_server_s_web_address_is_invalid"));
        let path = ftp_path.strip_prefix('/')
            .ok_or_else(|| io::Error::other(tr("could_not_convert_the_ftp_path_to_a_web_address")))?;
        let (first, rest) = path.split_once('/').unwrap_or((path, ""));
        let domain = (path.contains('/') || directory).then(|| website_folder(first)).flatten();
        let (mut url, relative) = if let Some(domain) = domain {
            (url::Url::parse(&format!("https://{domain}/")).map_err(|_| invalid())?, rest)
        } else if self.web_url.is_empty() {
            let host = self.host.get(..4).filter(|prefix| prefix.eq_ignore_ascii_case("ftp."))
                .and_then(|_| self.host.get(4..)).filter(|name| name.contains('.'))
                .unwrap_or(&self.host);
            let bracketed;
            let host = if host.contains(':') {
                bracketed = format!("[{host}]");
                &bracketed
            } else {
                host
            };
            let mut base = url::Url::parse("https://localhost/").map_err(|_| invalid())?;
            base.set_host(Some(host)).map_err(|_| invalid())?;
            let relative = if matches!(first, "public_html" | "www" | "htdocs" | "httpdocs")
                && (!rest.is_empty() || directory)
            {
                rest
            } else {
                path
            };
            (base, relative)
        } else {
            let base = self.web_base().ok_or_else(invalid)?;
            let root = self.web_root.trim_end_matches('/');
            let relative = if root.is_empty() {
                path
            } else if ftp_path == root {
                ""
            } else {
                ftp_path.strip_prefix(root).and_then(|rest| rest.strip_prefix('/'))
                    .ok_or_else(|| io::Error::other(tr("this_item_is_outside_the_web_root")))?
            };
            (base, relative)
        };
        if relative.split('/').any(|part| matches!(part, "." | "..")) {
            return Err(io::Error::other(tr("could_not_convert_the_ftp_path_to_a_web_address")));
        }
        {
            let mut segments = url.path_segments_mut().map_err(|_| io::Error::other(tr("the_web_address_is_invalid")))?;
            segments.pop_if_empty().extend(relative.split('/').filter(|part| !part.is_empty()));
            if directory { segments.push(""); }
        }
        Ok(url.into())
    }

    fn web_base(&self) -> Option<url::Url> {
        let url = url::Url::parse(&self.web_url).ok()?;
        (matches!(url.scheme(), "http" | "https") && url.host().is_some()
            && url.username().is_empty() && url.password().is_none()
            && url.query().is_none() && url.fragment().is_none()).then_some(url)
    }

    pub fn password(&self) -> io::Result<String> {
        String::from_utf8(protect(&self.protected, false)?).map_err(io::Error::other)
    }
}

fn website_folder(folder: &str) -> Option<String> {
    if folder.contains(['%', ':', '@', '#', '?', '\\']) {
        return None;
    }
    let url::Host::Domain(domain) = url::Host::parse(folder).ok()? else { return None };
    let (_, suffix) = domain.rsplit_once('.')?;
    if suffix.len() < 2 || !(suffix.bytes().all(|byte| byte.is_ascii_alphabetic()) || suffix.starts_with("xn--")) {
        return None;
    }
    domain.split('.').all(|label| {
        !label.is_empty() && label.len() <= 63 && !label.starts_with('-') && !label.ends_with('-')
            && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    }).then_some(domain)
}

fn protect(input: &[u8], encrypt: bool) -> io::Result<Vec<u8>> {
    if input.is_empty() { return Ok(Vec::new()); }
    let source = CRYPT_INTEGER_BLOB { cbData: input.len().try_into().map_err(io::Error::other)?, pbData: input.as_ptr().cast_mut() };
    let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
    let result = unsafe {
        if encrypt {
            CryptProtectData(&source, null(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        } else {
            CryptUnprotectData(&source, null_mut(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        }
    };
    if result == 0 { return Err(io::Error::last_os_error()); }
    let bytes = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe {
        if !encrypt { std::ptr::write_bytes(output.pbData, 0, output.cbData as usize); }
        LocalFree(output.pbData.cast());
    }
    Ok(bytes)
}

pub fn read(directory: &Path) -> io::Result<Vec<Profile>> {
    match fs::read(directory.join("ftp-servers.json")) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

pub fn update(directory: &Path, replace: Option<&Profile>, add: Option<Profile>) -> io::Result<Vec<Profile>> {
    fs::create_dir_all(directory)?;
    let lock = fs::OpenOptions::new().create(true).truncate(false).write(true).open(directory.join("ftp-servers.lock"))?;
    lock.try_lock().map_err(io::Error::from)?;
    let mut servers = read(directory)?;
    let removed_index = if let Some(old) = replace {
        let index = servers.iter().position(|profile| profile == old)
            .ok_or_else(|| io::Error::other(tr("the_server_entry_changed_reopen_nfm_and_try_again")))?;
        servers.remove(index);
        Some(index)
    } else {
        None
    };
    if let Some(profile) = add {
        if servers.iter().any(|server| server.name.eq_ignore_ascii_case(&profile.name)) {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, tr("an_ftp_server_with_this_name_already_exists")));
        }
        if let Some(index) = removed_index {
            servers.insert(index.min(servers.len()), profile);
        } else {
            servers.push(profile);
        }
    }
    write_servers(directory, &servers)?;
    Ok(servers)
}

pub fn reorder(directory: &Path, ordered_names: &[String]) -> io::Result<Vec<Profile>> {
    fs::create_dir_all(directory)?;
    let lock = fs::OpenOptions::new().create(true).truncate(false).write(true).open(directory.join("ftp-servers.lock"))?;
    lock.try_lock().map_err(io::Error::from)?;
    let mut current = read(directory)?;
    let mut servers = Vec::with_capacity(current.len());
    for name in ordered_names {
        if let Some(pos) = current.iter().position(|profile| &profile.name == name) {
            servers.push(current.remove(pos));
        }
    }
    servers.extend(current);
    write_servers(directory, &servers)?;
    Ok(servers)
}

pub fn reorder_bookmarks(directory: &Path, server_name: &str, ordered: &[String]) -> io::Result<Vec<Profile>> {
    fs::create_dir_all(directory)?;
    let lock = fs::OpenOptions::new().create(true).truncate(false).write(true).open(directory.join("ftp-servers.lock"))?;
    lock.try_lock().map_err(io::Error::from)?;
    let mut servers = read(directory)?;
    let server = servers
        .iter_mut()
        .find(|profile| profile.name == server_name)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, tr("ftp_server_not_found")))?;
    let mut current = std::mem::take(&mut server.bookmarks);
    let mut reordered = Vec::with_capacity(current.len());
    for path in ordered {
        let normalized = normalize_bookmark(path);
        if let Some(pos) = current.iter().position(|item| item == &normalized) {
            reordered.push(current.remove(pos));
        }
    }
    reordered.extend(current);
    server.bookmarks = reordered;
    write_servers(directory, &servers)?;
    Ok(servers)
}

fn write_servers(directory: &Path, servers: &[Profile]) -> io::Result<()> {
    let temp = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer_pretty(temp.as_file(), servers)?;
    temp.as_file().sync_all()?;
    temp.persist(directory.join("ftp-servers.json")).map_err(|error| error.error)?;
    Ok(())
}

pub fn normalize_bookmark(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "/" {
        "/".into()
    } else if trimmed.starts_with('/') {
        trimmed.into()
    } else {
        format!("/{trimmed}")
    }
}

pub fn toggle_bookmark(directory: &Path, server_name: &str, path: &str) -> io::Result<Vec<Profile>> {
    fs::create_dir_all(directory)?;
    let lock = fs::OpenOptions::new().create(true).truncate(false).write(true).open(directory.join("ftp-servers.lock"))?;
    lock.try_lock().map_err(io::Error::from)?;
    let mut servers = read(directory)?;
    let server = servers
        .iter_mut()
        .find(|profile| profile.name == server_name)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, tr("ftp_server_not_found")))?;
    let normalized = normalize_bookmark(path);
    if server.bookmarks.iter().any(|item| item == &normalized) {
        server.bookmarks.retain(|item| item != &normalized);
    } else {
        server.bookmarks.push(normalized);
    }
    let temp = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer_pretty(temp.as_file(), &servers)?;
    temp.as_file().sync_all()?;
    temp.persist(directory.join("ftp-servers.json")).map_err(|error| error.error)?;
    Ok(servers)
}

pub struct Editor {
    pub original: Option<Profile>,
    profile: Profile,
    password: String,
    focus: bool,
    pub error: Option<String>,
}

pub enum EditAction { Pending, Cancel, Save(Profile) }

impl Editor {
    pub fn new(original: Option<Profile>) -> Self {
        let profile = original.clone().unwrap_or(Profile {
            name: String::new(), host: String::new(), port: 21, user: String::new(),
            tls: true, allow_invalid_cert: false, initial: "/".into(), web_url: String::new(), web_root: String::new(), bookmarks: Vec::new(), protected: Vec::new(),
        });
        Self { original, profile, password: String::new(), focus: true, error: None }
    }

    pub fn show(&mut self, ctx: &egui::Context) -> EditAction {
        let heading = if self.original.is_some() {
            tr("edit_ftp_server")
        } else {
            tr("add_ftp_server")
        };
        let (inner, should_close) = glass::modal(ctx, Id::new("ftp-server-editor"), 360.0, |ui| {
            ui.label(RichText::new(heading).size(16.0).strong());
            ui.add_space(10.0);
            egui::Grid::new("ftp-profile-fields").num_columns(2).spacing([14.0, 9.0]).show(ui, |ui| {
                ui.label(tr("display_name"));
                let name_field = ui.add(
                    TextEdit::singleline(&mut self.profile.name)
                        .desired_width(250.0)
                        .min_size(vec2(250.0, 28.0)),
                );
                if std::mem::take(&mut self.focus) {
                    name_field.request_focus();
                }
                ui.end_row();
                ui.label(tr("server"));
                ui.add(
                    TextEdit::singleline(&mut self.profile.host)
                        .desired_width(250.0)
                        .min_size(vec2(250.0, 28.0))
                        .hint_text(tr("ftp_example_com")),
                );
                ui.end_row();
                ui.label(tr("port"));
                ui.add(egui::DragValue::new(&mut self.profile.port).range(1..=65535));
                ui.end_row();
                ui.label(tr("username"));
                ui.add(
                    TextEdit::singleline(&mut self.profile.user)
                        .desired_width(250.0)
                        .min_size(vec2(250.0, 28.0))
                        .hint_text(tr("leave_blank_for_anonymous_access")),
                );
                ui.end_row();
                ui.label(tr("password"));
                ui.add(
                    TextEdit::singleline(&mut self.password)
                        .desired_width(250.0)
                        .min_size(vec2(250.0, 28.0))
                        .password(true)
                        .hint_text(if self.original.is_some() {
                            tr("leave_blank_to_keep_the_saved_password")
                        } else {
                            tr("password")
                        }),
                );
                ui.end_row();
                ui.label(tr("initial_directory"));
                ui.add(
                    TextEdit::singleline(&mut self.profile.initial)
                        .desired_width(250.0)
                        .min_size(vec2(250.0, 28.0)),
                );
                ui.end_row();
                ui.label(tr("web_address"));
                ui.add(TextEdit::singleline(&mut self.profile.web_url)
                    .desired_width(250.0).min_size(vec2(250.0, 28.0))
                    .hint_text(tr("https_example_com")));
                ui.end_row();
                ui.label(tr("web_root_ftp"));
                ui.add(TextEdit::singleline(&mut self.profile.web_root)
                    .desired_width(250.0).min_size(vec2(250.0, 28.0))
                    .hint_text("/public_html"));
                ui.end_row();
            });
            ui.add_space(6.0);
            ui.checkbox(&mut self.profile.tls, tr("encrypted_connection_explicit_ftps"));
            if self.profile.tls {
                ui.checkbox(&mut self.profile.allow_invalid_cert, tr("skip_certificate_verification_shared_hosting"));
                if self.profile.allow_invalid_cert {
                    ui.label(
                        RichText::new(tr("certificate_verification_is_disabled_use_this_option_for_trusted_servers_only"))
                            .size(12.0)
                            .color(theme::muted(ui)),
                    );
                }
            } else {
                ui.label(
                    RichText::new(tr("plain_ftp_transfers_passwords_and_files_without_encryption"))
                        .size(12.0)
                        .color(theme::muted(ui)),
                );
            }
            if let Some(message) = &self.error {
                ui.add_space(4.0);
                ui.colored_label(ui.visuals().error_fg_color, message);
            }
            ui.add_space(12.0);
            let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if glass::primary_button(ui, tr("save_and_connect"), true).clicked() || enter {
                    match self.finish() {
                        Ok(profile) => EditAction::Save(profile),
                        Err(error) => {
                            self.error = Some(error.to_string());
                            EditAction::Pending
                        }
                    }
                } else if glass::secondary_button(ui, tr("cancel"), true).clicked() {
                    EditAction::Cancel
                } else {
                    EditAction::Pending
                }
            })
            .inner
        });
        if should_close { EditAction::Cancel } else { inner }
    }

    fn finish(&self) -> io::Result<Profile> {
        let mut profile = self.profile.clone();
        profile.web_url = profile.web_url.trim().to_owned();
        profile.web_root = normalize_bookmark(&profile.web_root);
        if !profile.web_url.is_empty() && profile.web_base().is_none() {
            return Err(io::Error::other(tr("enter_an_http_or_https_web_address_without_a_query_string")));
        }
        if profile.web_root.chars().any(char::is_control)
            || profile.web_root.split('/').any(|part| matches!(part, "." | ".."))
        {
            return Err(io::Error::other(tr("enter_a_valid_ftp_web_root")));
        }
        profile.host = profile.host.trim().trim_start_matches('[').trim_end_matches(']').to_owned();
        profile.name = profile.name.trim().to_owned();
        profile.user = profile.user.trim().to_owned();
        profile.initial = profile.initial.trim().to_owned();
        if profile.name.is_empty() { profile.name = profile.host.clone(); }
        if profile.initial.is_empty() { profile.initial.push('/'); }
        if profile.host.is_empty() || profile.host.contains(['/', '\\', '@', '?', '#'])
            || profile.host.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return Err(io::Error::other(tr("enter_the_hostname_and_port_in_their_respective_fields")));
        }
        if profile.host.contains(':') && profile.host.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(io::Error::other(tr("enter_the_port_in_the_separate_port_field")));
        }
        if [&profile.user, &profile.initial, &self.password].iter().any(|text| text.contains(['\r', '\n', '\0'])) {
            return Err(io::Error::other(tr("the_username_password_and_path_must_each_be_a_single_line")));
        }
        if !profile.tls {
            profile.allow_invalid_cert = false;
        }
        if !self.password.is_empty() {
            profile.protected = protect(self.password.as_bytes(), true)
                .map_err(|error| io::Error::other(trf("windows_could_not_protect_the_password", &[("error", format!("{}", error))])))?;
        } else if self.original.as_ref().is_some_and(|old| {
            old.host != profile.host || old.port != profile.port || old.user != profile.user || old.tls != profile.tls
        }) {
            profile.protected.clear();
        }
        Ok(profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_profile(name: &str, host: &str, password: &str) -> Profile {
        Profile {
            name: name.into(),
            host: host.into(),
            port: 21,
            user: "kullanici".into(),
            tls: true,
            allow_invalid_cert: false,
            initial: "/".into(),
            web_url: String::new(),
            web_root: String::new(),
            bookmarks: Vec::new(),
            protected: protect(password.as_bytes(), true).unwrap(),
        }
    }

    #[test]
    fn opens_ftp_paths_on_the_inferred_website_without_configuration() {
        let mut profile = test_profile("Site", "FTP.example.com", "");
        assert_eq!(profile.file_web_url("/public_html/a b#.html", false).unwrap(),
            "https://example.com/a%20b%23.html");
        assert_eq!(profile.file_web_url("/pages/index.html", false).unwrap(),
            "https://example.com/pages/index.html");
        assert_eq!(profile.file_web_url("/public_html", true).unwrap(), "https://example.com/");
        assert!(profile.file_web_url("/public_html/../index.html", false).is_err());
        profile.host = "::1".into();
        assert_eq!(profile.file_web_url("/index.html", false).unwrap(), "https://[::1]/index.html");
    }

    #[test]
    fn uses_the_website_folder_as_host_without_removing_the_rest_of_the_path() {
        let mut profile = test_profile("Site", "ftp.example.net", "");
        let path = "/example.org/root/index.html";
        assert_eq!(profile.file_web_url(path, false).unwrap(), "https://example.org/root/index.html");
        profile.web_url = "https://example.net/".into();
        assert_eq!(profile.file_web_url(path, false).unwrap(), "https://example.org/root/index.html");
        assert_eq!(profile.file_web_url("/example.org/root/A b#.html", false).unwrap(),
            "https://example.org/root/A%20b%23.html");
        assert_eq!(profile.file_web_url("/example.org", true).unwrap(), "https://example.org/");
        assert_eq!(profile.file_web_url("/index.html", false).unwrap(), "https://example.net/index.html");
        assert_eq!(profile.file_web_url("/assets.v2/index.html", false).unwrap(),
            "https://example.net/assets.v2/index.html");
        assert!(website_folder("user@example.com").is_none());
    }

    #[test]
    fn maps_ftp_website_paths_and_encodes_filename_characters() {
        let mut profile = test_profile("Site", "ftp.example.com", "");
        profile.web_url = "https://example.com/blog/".into();
        profile.web_root = "/public_html".into();
        assert_eq!(
            profile.file_web_url("/public_html/A b#%?.html", false).unwrap(),
            "https://example.com/blog/A%20b%23%25%3F.html"
        );
        assert_eq!(
            profile.file_web_url("/public_html/docs", true).unwrap(),
            "https://example.com/blog/docs/"
        );
        assert_eq!(profile.file_web_url("/public_html", true).unwrap(), "https://example.com/blog/");
        assert!(profile.file_web_url("/public_html-old/index.html", false).is_err());
        assert!(profile.file_web_url("/public_html/../index.html", false).is_err());
    }

    #[test]
    fn dpapi_protects_and_restores_passwords() {
        let encrypted = protect("gizli-parola-123!".as_bytes(), true).unwrap();
        assert_ne!(encrypted, b"gizli-parola-123!");
        let profile = Profile {
            name: "Sunucu".into(),
            host: "ftp.ornek.com".into(),
            port: 21,
            user: "ali".into(),
            tls: true,
            allow_invalid_cert: false,
            initial: "/".into(),
            web_url: String::new(),
            web_root: String::new(),
            bookmarks: Vec::new(),
            protected: encrypted,
        };
        assert_eq!(profile.password().unwrap(), "gizli-parola-123!");
    }

    #[test]
    fn normalize_and_toggle_bookmarks_persist_and_survive_edit() {
        assert_eq!(normalize_bookmark("/"), "/");
        assert_eq!(normalize_bookmark("public_html/"), "/public_html");
        assert_eq!(normalize_bookmark("/var/www///"), "/var/www");

        let dir = tempfile::tempdir().unwrap();
        let mut profile = test_profile("Sample", "ftp.example.net", "gizli");
        update(dir.path(), None, Some(profile.clone())).unwrap();

        let after_add = toggle_bookmark(dir.path(), "Sample", "public_html/").unwrap();
        assert_eq!(after_add[0].bookmarks, ["/public_html"]);

        let after_second = toggle_bookmark(dir.path(), "Sample", "/").unwrap();
        assert_eq!(after_second[0].bookmarks, ["/public_html", "/"]);

        // Sunucu düzenlenirken mevcut yer imleri korunmalıdır.
        profile = after_second[0].clone();
        let mut editor = Editor::new(Some(profile.clone()));
        editor.profile.allow_invalid_cert = true;
        let edited = editor.finish().unwrap();
        assert_eq!(edited.bookmarks, ["/public_html", "/"]);

        let after_remove = toggle_bookmark(dir.path(), "Sample", "/public_html").unwrap();
        assert_eq!(after_remove[0].bookmarks, ["/"]);
    }

    #[test]
    fn legacy_profiles_default_allow_invalid_cert_to_false_and_preserve_password() {
        let legacy_json = r#"[{"name":"Eski","host":"ftp.ornek.com","port":21,"user":"ali","tls":true,"initial":"/"}]"#;
        let parsed: Vec<Profile> = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(parsed.len(), 1);
        assert!(!parsed[0].allow_invalid_cert);

        let mut original = test_profile("Sample", "ftp.example.net", "gizli123");
        original.allow_invalid_cert = false;
        let mut editor = Editor::new(Some(original.clone()));
        editor.profile.allow_invalid_cert = true;
        let updated = editor.finish().unwrap();
        assert!(updated.allow_invalid_cert);
        assert_eq!(updated.password().unwrap(), "gizli123");
    }

    #[test]
    fn profiles_can_be_saved_updated_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read(dir.path()).unwrap().is_empty());

        let first = test_profile("Beta", "beta.ornek.com", "p1");
        let second = test_profile("Alfa", "alfa.ornek.com", "p2");
        let list = update(dir.path(), None, Some(first.clone())).unwrap();
        assert_eq!(list.len(), 1);
        let list = update(dir.path(), None, Some(second.clone())).unwrap();
        // Yeni eklenen sunucu eklenme sırasını korumalıdır.
        assert_eq!(list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Beta", "Alfa"]);

        // Aynı adla ekleme reddedilmelidir.
        let duplicate = update(dir.path(), None, Some(test_profile("alfa", "diger.com", "p3")));
        assert_eq!(duplicate.unwrap_err().kind(), io::ErrorKind::AlreadyExists);

        // Güncelleme eski kaydı aynı konumda değiştirmelidir.
        let updated_beta = test_profile("Gamma", "gamma.ornek.com", "p4");
        let list = update(dir.path(), Some(&first), Some(updated_beta.clone())).unwrap();
        assert_eq!(list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Gamma", "Alfa"]);

        // Yeniden sıralama kalıcı olmalıdır.
        let list = reorder(dir.path(), &["Alfa".into(), "Gamma".into()]).unwrap();
        assert_eq!(list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Alfa", "Gamma"]);

        // Silme kaydı kaldırmalıdır.
        let list = update(dir.path(), Some(&second), None).unwrap();
        assert_eq!(list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Gamma"]);
        assert_eq!(read(dir.path()).unwrap(), list);
    }

    #[test]
    fn reorder_bookmarks_preserves_order_and_unlisted_items() {
        let dir = tempfile::tempdir().unwrap();
        let profile = test_profile("Sample", "ftp.example.net", "gizli");
        update(dir.path(), None, Some(profile)).unwrap();
        toggle_bookmark(dir.path(), "Sample", "/bir").unwrap();
        toggle_bookmark(dir.path(), "Sample", "/iki").unwrap();
        toggle_bookmark(dir.path(), "Sample", "/uc").unwrap();

        let list = reorder_bookmarks(dir.path(), "Sample", &["/uc".into(), "/bir".into()]).unwrap();
        assert_eq!(list[0].bookmarks, ["/uc", "/bir", "/iki"]);
        assert_eq!(read(dir.path()).unwrap()[0].bookmarks, ["/uc", "/bir", "/iki"]);
    }
}

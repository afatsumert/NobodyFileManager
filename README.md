<div align="center">

<img src="assets/app-icon.svg" width="88" height="88" alt="NobodyFileManager icon">

# NobodyFileManager (NFM)

**A fast, modern Windows file manager built with Rust — combining local browsing, split panes, FTP/FTPS, WebView2 tabs, and an integrated PowerShell terminal in one window.**

[English](#english) · [Türkçe](#türkçe) · [Download Latest Release](https://github.com/afatsumert/NobodyFileManager/releases/latest)

[![Latest Release](https://img.shields.io/github/v/release/afatsumert/NobodyFileManager?style=flat-square&label=Release&color=2563eb)](https://github.com/afatsumert/NobodyFileManager/releases/latest)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0ea5e9?style=flat-square)](https://github.com/afatsumert/NobodyFileManager/releases/latest)
[![Built with Rust](https://img.shields.io/badge/Built%20with-Rust-f97316?style=flat-square)](Cargo.toml)
[![Publish Windows release](https://img.shields.io/github/actions/workflow/status/afatsumert/NobodyFileManager/release.yml?branch=main&style=flat-square&label=Windows%20Release)](https://github.com/afatsumert/NobodyFileManager/actions/workflows/release.yml)

</div>

---

<a id="english"></a>

## English

**NobodyFileManager (NFM)** is a lightweight, native-feeling Windows file manager written in Rust with `eframe`/`egui` and custom OpenGL visual effects. It is designed for daily file workflows as well as web and remote server management without switching apps.

<div align="center">
  <img src="docs/screenshots/nfm-dark-en.png" alt="NobodyFileManager Dark Theme in English" width="100%">
  <p><em>Dark theme with custom folder colors, document previews, image thumbnails, Quick Access, and tabs.</em></p>
</div>

### Download for Windows

| Package | Description | Download |
| :--- | :--- | :--- |
| **Windows Installer (`.exe`)** | Standard Inno Setup 6 installer (`NobodyFileManager-Setup-x64.exe`, English & Turkish setup UI, no admin privileges required) | [Download Installer](https://github.com/afatsumert/NobodyFileManager/releases/latest/download/NobodyFileManager-Setup-x64.exe) |
| **Portable Executable (`.exe`)** | Standalone single-file executable (`NobodyFileManager-Portable-x64.exe`), no installation needed | [Download Portable](https://github.com/afatsumert/NobodyFileManager/releases/latest/download/NobodyFileManager-Portable-x64.exe) |
| **SHA-256 Checksums** | Cryptographic verification hashes for both release binaries | [View `SHA256SUMS.txt`](https://github.com/afatsumert/NobodyFileManager/releases/latest/download/SHA256SUMS.txt) |
| **All Releases & Notes** | Full changelog and previous versions on GitHub Releases | [GitHub Releases](https://github.com/afatsumert/NobodyFileManager/releases/latest) |

> **Requirement:** Windows 10/11 (x64). Web tabs use Microsoft Edge WebView2 Runtime (already installed on modern Windows 10/11 systems).

### More Views

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/nfm-split-tr.png" alt="Split View with Independent Pane Layouts" width="100%">
      <br>
      <sub><b>Split View:</b> Horizontal/vertical split panes with independent view modes, sorting, and drag-and-drop between panes.</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/nfm-light-en.png" alt="Light Theme" width="100%">
      <br>
      <sub><b>Light & Dark Themes:</b> Clean translucent surfaces that adapt instantly between Dark and Light mode.</sub>
    </td>
  </tr>
</table>

### Key Features

| Area | Capabilities |
| :--- | :--- |
| **Tabs, Split Panes & Sessions** | Multi-tab browsing, horizontal/vertical split views, independent view mode (`List`, `Details`, `Grid`) and sorting per pane, middle-click folders/shortcuts to open in a new tab, multi-window launch (`Open in new window`), multi-tab close confirmation (`Close all` / `Close current tab only`), and optional session restore on launch. |
| **Built-in Archive Support** | Open and browse `.zip`, `.rar`, and `.7z` archives like regular folders (including password-protected archives), extract in-place or to a subfolder, and compress selected files/folders into `.zip`. |
| **Details & Preview Pane** | Toggleable right-hand preview panel (`Alt+P`) with instant previews for images/SVG, text/code, PDF, audio & video playback, archive contents, and an offline WebGL **3D Model Viewer** (`.obj`, `.stl`, `.glb`, `.gltf`, `.ply`). |
| **File Operations & Visuals** | Inline renaming (`F2` or slow click), marquee & multi-selection, drag-and-drop (`Ctrl` copy, `Shift` move, right-drag menu), custom folder colors, document leaf previews, and real image thumbnails. |
| **FTP & Explicit FTPS** | Saved FTP/FTPS profiles with DPAPI-encrypted credentials, recursive folder transfers & non-empty directory deletion, upload conflict prompts, remote bookmarks, and "Open in Web Tab" support. |
| **WebView2 Browser & Drag-to-Web Upload** | Open web pages and published FTP URLs inside NFM tabs with web bookmarks and unified toolbar height. Drag files directly from **local folders or FTP servers** into web pages (such as Gmail attachments or HTML5 upload drop zones). Press **F12** or click the code icon in the web address bar to open the active page in Edge DevTools. **Device preview** supports portrait and landscape, a resizable **Responsive** viewport, and editable device profiles that are saved between sessions. |
| **Integrated PowerShell** | Embedded PowerShell console scoped to the active directory, plus an optional local HTTPS development server. |
| **Bilingual UI & Themes** | Instant switching between **English** and **Türkçe** plus **Dark / Light** theme in **Settings**. Preferences persist automatically. |

### In-App Update Notifications & Publishing New Releases

- **For users:** NFM periodically checks GitHub Releases for new **stable** versions (`vX.Y.Z`, ignoring drafts and pre-releases). When a newer version is published, a subtle notice appears in the bottom status bar with **View release** (opens the GitHub release page in your browser so installation remains your choice) and **Hide this version** buttons.
- **For maintainers:** Bump `version` in [`Cargo.toml`](Cargo.toml) (e.g. `0.1.2`) and push to `main` (or push a matching `vX.Y.Z` tag). The [`Publish Windows release`](.github/workflows/release.yml) GitHub Actions workflow automatically runs tests, compiles `nfm.exe`, packages `NobodyFileManager-Setup-x64.exe` and `NobodyFileManager-Portable-x64.exe`, generates `SHA256SUMS.txt`, and publishes a GitHub Release.

### Build from Source (Windows)

Install [Rust](https://www.rust-lang.org/tools/install), the Visual Studio C++ build tools, and the [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/). NFM links `WebView2LoaderStatic.lib` from the [Microsoft.Web.WebView2 NuGet SDK](https://www.nuget.org/packages/Microsoft.Web.WebView2). `build.rs` discovers the SDK automatically in your NuGet package cache, or you can set `WEBVIEW2_SDK_DIR` to its `build/native` folder.

```powershell
cargo build --release
cargo test
```

Run `target/release/nfm.exe`. FTP/FTPS and the local HTTPS helper use Python on `PATH` (local HTTPS also requires Python's `cryptography` package).

### Contribute Translations

Edit [`locales/en.json`](locales/en.json) and [`locales/tr.json`](locales/tr.json). See the [translation guide](locales/README.md) for placeholder rules, automated checks, and testing translations without rebuilding.

---

<a id="türkçe"></a>

## Türkçe

**NobodyFileManager (NFM)**, Rust ile (`eframe`/`egui` ve özel OpenGL görsel efektleriyle) geliştirilmiş hızlı ve modern bir Windows dosya yöneticisidir. Yerel dosya gezinme, bölünmüş görünüm, FTP/FTPS sunucu yönetimi, WebView2 web sekmeleri ve pencere içi PowerShell terminalini tek pencerede birleştirir.

<div align="center">
  <img src="docs/screenshots/nfm-split-tr.png" alt="NobodyFileManager Türkçe Bölünmüş Görünüm" width="100%">
  <p><em>Türkçe arayüzde yatay/dikey bölünmüş görünüm, bölmelere özel simge/ayrıntı görünümü, özel klasör renkleri ve sekmeler.</em></p>
</div>

### Windows için İndir

| Paket | Açıklama | İndirme Bağlantısı |
| :--- | :--- | :--- |
| **Kurulabilir Yükleyici (`.exe`)** | Inno Setup 6 tabanlı standart kurulum sihirbazı (`NobodyFileManager-Setup-x64.exe`, Türkçe ve İngilizce kurulum, yönetici izni gerektirmez) | [Kurulum Dosyasını İndir](https://github.com/afatsumert/NobodyFileManager/releases/latest/download/NobodyFileManager-Setup-x64.exe) |
| **Taşınabilir Sürüm (`.exe`)** | Kurulum gerektirmeyen tek dosya yürütülebilir sürüm (`NobodyFileManager-Portable-x64.exe`) | [Taşınabilir Sürümü İndir](https://github.com/afatsumert/NobodyFileManager/releases/latest/download/NobodyFileManager-Portable-x64.exe) |
| **SHA-256 Doğrulama** | Her iki dosya için SHA-256 bütünlük özetleri | [`SHA256SUMS.txt` dosyasını gör](https://github.com/afatsumert/NobodyFileManager/releases/latest/download/SHA256SUMS.txt) |
| **Tüm Sürümler** | Sürüm notları ve geçmiş sürümler | [GitHub Sürüm Sayfası](https://github.com/afatsumert/NobodyFileManager/releases/latest) |

> **Gereksinim:** Windows 10/11 (x64). Web sekmeleri Microsoft Edge WebView2 Runtime kullanır (güncel Windows 10/11 sistemlerinde hazır gelir).

### Diğer Görünümler

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/nfm-dark-en.png" alt="Koyu Tema ve Klasör Önizlemeleri" width="100%">
      <br>
      <sub><b>Koyu Tema & Klasör Renkleri:</b> Özel klasör renkleri, içerik önizlemeli klasör simgeleri ve gerçek görsel küçük resimleri.</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/nfm-light-en.png" alt="Açık Tema Görünümü" width="100%">
      <br>
      <sub><b>Açık Tema:</b> Aydınlık çalışma ortamları için yumuşak geçişli açık renk paleti ve şeffaf menüler.</sub>
    </td>
  </tr>
</table>

### Öne Çıkan Özellikler

| Alan | Yetenekler |
| :--- | :--- |
| **Sekmeler, Bölünmüş Görünüm ve Oturum** | Tek pencerede çoklu sekme, yatay/dikey bölünebilen bölmeler, her bölme için bağımsız görünüm (`Liste`, `Ayrıntılar`, `Simge`) ve sıralama, orta tekerlek ile klasör ve kısayolları yeni sekmede açma, çoklu pencere desteği, birden fazla sekme açıkken kapatma uyarısı (`Hepsini kapat` / `Sadece geçerli sekmeyi kapat`) ve açılışta son oturumu geri yükleme. |
| **Dahili Arşiv Desteği** | `.zip`, `.rar` ve `.7z` arşivlerini klasör gibi açıp içinde gezinme (şifreli arşivler dahil), buraya veya alt klasöre çıkarma ve seçili öğeleri `.zip` olarak sıkıştırma. |
| **Ayrıntılar ve Önizleme Paneli** | Sağ tarafta açılıp kapanabilen önizleme paneli (`Alt+P`) ile görsel/SVG, metin/kod, PDF, müzik/video oynatma, arşiv özeti ve çevrimdışı WebGL **3D Model Görüntüleyici** (`.obj`, `.stl`, `.glb`, `.gltf`, `.ply`). |
| **Dosya İşlemleri ve Görsellik** | Yerinde yeniden adlandırma (`F2` veya yavaş tıklama), alan sürükleyerek çoklu seçim, sürükle-bırak (`Ctrl` ile kopyala, `Shift` ile taşı, sağ tıkla sürüklemede taşıma/kopyalama menüsü), klasör renklendirme ve görsel önizlemeleri. |
| **FTP ve Explicit FTPS** | DPAPI ile şifrelenmiş sunucu profilleri, alt klasörleriyle toplu aktarım ve dolu klasör silme, yükleme çakışma seçenekleri, uzak klasör yer imleri ve FTP dosyalarını WebView2 sekmesinde açma. |
| **WebView2 Sekmeleri ve Web’e Sürükle-Bırak** | Uygulamadan ayrılmadan web sayfalarını ve yayımlanan FTP bağlantılarını açma, web yer imleri yönetimi. **Yerel klasörlerden veya FTP sunucularından** sürüklenen dosyaları doğrudan Gmail eklerine veya dosya yükleme destekleyen web sayfalarına bırakma. Etkin sayfanın Edge geliştirici araçlarını açmak için **F12** tuşuna bas veya web adres çubuğundaki kod simgesine tıkla. **Cihaz önizleme** dikey ve yatay görünümü, serbest boyutlandırılabilen **Responsive** seçeneğini ve düzenlenip kalıcı olarak kaydedilebilen cihaz profillerini destekler. |
| **Dahili PowerShell ve Yerel HTTPS** | Açık klasörde başlayan pencere içi PowerShell terminali ve tek tıkla yerel HTTPS geliştirme sunucusu. |
| **Türkçe / İngilizce ve Tema** | **Ayarlar** menüsünden anında **Türkçe / English** dil değişimi ve **Koyu / Açık Tema** seçimi; tüm tercihler otomatik kaydedilir. |

### Uygulama İçi Güncelleme Bildirimi ve Yeni Sürüm Yayımlama

- **Kullanıcılar için:** NFM, GitHub Releases üzerinden yeni **kararlı** sürümleri (`vX.Y.Z`) otomatik olarak kontrol eder (taslak ve önizleme sürümleri yok sayılır). Yeni bir sürüm yayımlandığında alt durum çubuğunda **NFM vX.Y.Z yayınlandı** bildirimi görünür; **Sürümü gör** düğmesi tarayıcıda doğrudan GitHub sürüm sayfasını açar, **Bu sürümü gizle** ise o sürüm için bildirimi kapatır. Kurulum tamamen kullanıcının seçimiyle başlar.
- **Geliştirici için:** Yeni güncelleme yayımlamak için [`Cargo.toml`](Cargo.toml) içindeki `version` değerini artırman (ör. `0.1.2`) ve `main` dalına push etmen yeterlidir. [`Publish Windows release`](.github/workflows/release.yml) iş akışı testleri çalıştırır, `nfm.exe` derler, `NobodyFileManager-Setup-x64.exe` ile `NobodyFileManager-Portable-x64.exe` paketlerini hazırlar ve yeni sürümü otomatik olarak GitHub Releases’e yükler.

### Kaynaktan Derleme (Windows)

[Rust](https://www.rust-lang.org/tools/install), Visual Studio C++ derleme araçları ve [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) kurulu olmalıdır. NFM, [Microsoft.Web.WebView2 NuGet SDK](https://www.nuget.org/packages/Microsoft.Web.WebView2) yükleyicisini bağlar. `build.rs` SDK’yı NuGet önbelleğinde otomatik bulur; farklı bir konumdaki SDK için `WEBVIEW2_SDK_DIR` ortam değişkenini `build/native` klasörüne ayarlayabilirsin.

```powershell
cargo build --release
cargo test
```

Çıktı olarak `target/release/nfm.exe` dosyasını çalıştır. FTP/FTPS ve yerel HTTPS yardımcısı için Python `PATH` üzerinde olmalıdır (yerel HTTPS ayrıca Python `cryptography` paketini kullanır).

### Çeviriye Katkı

[`locales/tr.json`](locales/tr.json) ve [`locales/en.json`](locales/en.json) dosyalarını düzenleyebilirsin. Yer tutucu kuralları, otomatik doğrulama testleri ve derlemeden çeviri deneme adımları [çeviri rehberinde](locales/README.md) yer alır.

---

## Third-Party Icons / Üçüncü Taraf Simgeler

The included Lucide icons retain their original license. / Dahil edilen Lucide simgeleri kendi lisanslarıyla dağıtılır. [Lucide license / Lucide lisansı](assets/lucide/LICENSE)

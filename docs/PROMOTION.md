# NobodyFileManager — Dağıtım ve Tanıtım Paketi

Bu belge, **NobodyFileManager (NFM)** projesinin GitHub, paket yöneticileri ve geliştirici/Windows topluluklarında hızlıca paylaşılabilmesi için hazır metinleri ve komutları içerir.

---

## 1. GitHub Depo Ayarları (About Bölümü)

GitHub deposunun sağ üstündeki **About → dişli simgesi** üzerinden aşağıdakileri yapıştır:

- **Description:**
  `Fast, modern Windows Explorer alternative built with Rust — split panes, FTP/FTPS, built-in ZIP/RAR/7z browsing, 3D/media preview pane, WebView2 tabs with drag-to-web upload, and PowerShell terminal.`
- **Website:**
  `https://github.com/afatsumert/NobodyFileManager/releases/latest`
- **Topics:**
  `windows`, `file-manager`, `explorer-alternative`, `rust`, `egui`, `webview2`, `ftp-client`, `archive-manager`, `open-source`, `windows-11`

---

## 2. Winget (Windows Package Manager) Gönderimi

`v0.1.3` için gerçek SHA-256 ile hazırlanmış çok dosyalı manifesto şu klasördedir:
`packaging/winget/CoMert.NobodyFileManager/0.1.3/`

Yerel doğrulama için:
```powershell
winget validate --manifest packaging\winget\CoMert.NobodyFileManager\0.1.3
```

`microsoft/winget-pkgs` deposuna PR açmak için:
1. `https://github.com/microsoft/winget-pkgs` deposunu fork et.
2. `packaging/winget/CoMert.NobodyFileManager/0.1.3/` klasörünü fork içinde şu yola kopyala:
   `manifests/c/CoMert/NobodyFileManager/0.1.3/`
3. PR aç (veya `wingetcreate submit packaging\winget\CoMert.NobodyFileManager\0.1.3` komutunu kullan).

---

## 3. Scoop Manifestosu

`v0.1.3` taşınabilir sürümü ve otomatik güncelleme (`autoupdate`) kuralı hazır:
`packaging/scoop/nobody-file-manager.json`

Kullanıcılar doğrudan test etmek için kendi Scoop bucket’ına ekleyebilir veya `ScoopInstaller/Extras` deposuna PR açabilirsin:
```powershell
scoop install packaging\scoop\nobody-file-manager.json
```

---

## 4. Reddit Paylaşım Metni (`r/windows`, `r/software`, `r/rust`, `r/opensource`)

**Başlık:**
> I built NobodyFileManager (NFM) — a fast, open-source Windows Explorer alternative in Rust with split panes, FTP/FTPS, built-in ZIP/RAR/7z browsing, 3D/media preview pane, and WebView2 tabs

**Metin:**
```markdown
Hi everyone,

I've been building **NobodyFileManager (NFM)**, a lightweight open-source Windows file manager written in Rust (`eframe`/`egui` + WebView2).

The goal was to stop constantly jumping between Explorer, an FTP client, an archive extractor, a preview tool, a browser tab, and PowerShell.

**What it includes right now (v0.1.3):**
- **Tabs, Split Panes & Session Restore:** Horizontal/vertical split views with independent view modes (`List`, `Details`, `Grid`) and sorting per pane, multi-tab close confirmation, and optional session restore on launch.
- **Built-in Archive Support:** Browse `.zip`, `.rar`, and `.7z` archives like normal folders (including password-protected archives), extract in-place/subfolder, and create `.zip` archives.
- **Details & Preview Pane (`Alt+P`):** Instant previews for images/SVG, code/text, PDF, audio & video playback, archive summaries, and an offline WebGL **3D Model Viewer** (`.obj`, `.stl`, `.glb`, `.gltf`, `.ply`).
- **FTP & Explicit FTPS:** DPAPI-encrypted saved profiles, recursive folder transfers and non-empty directory deletion, remote bookmarks, and "Open in Web Tab".
- **WebView2 Browser Tabs + Drag-to-Web Upload:** Open web pages side-by-side with your files and drag files directly from **local folders or FTP servers** into web upload drop zones (like Gmail attachments). Includes F12 Edge DevTools and responsive device preview.
- **Integrated PowerShell Terminal** scoped to the active directory + optional local HTTPS dev server.
- **Bilingual UI (English / Turkish)** & Dark/Light themes.

**Download (Installer & Portable, no admin rights required):**
https://github.com/afatsumert/NobodyFileManager/releases/latest

**Source code (MIT):**
https://github.com/afatsumert/NobodyFileManager

Would love to hear feedback, bug reports, or feature ideas!
```

---

## 5. Hacker News (Show HN) Metni

**Başlık:**
> Show HN: NobodyFileManager – Open-source Windows file manager in Rust with split panes, FTP, archives, and WebView2 tabs

**Metin:**
```text
Hi HN,

I built NobodyFileManager (NFM), a native-feeling open-source Windows file manager written in Rust using eframe/egui, custom OpenGL glass surfaces, and WebView2.

I wanted a single fast desktop workspace for local files, FTP/FTPS servers, archives (.zip/.rar/.7z), rich previews (PDF, audio, video, and an offline WebGL 3D viewer for OBJ/STL/GLB/GLTF/PLY), and embedded PowerShell. You can also open a WebView2 tab (e.g. Gmail or a web upload form) in one split pane and drag files directly from local folders or FTP into the page.

Repo & Windows binaries (installer + portable, MIT):
https://github.com/afatsumert/NobodyFileManager

Happy to answer any technical questions about combining egui, WebView2, and Win32 APIs in Rust!
```

---

## 6. AlternativeTo Ekleme Bilgileri

`https://alternativeto.net/manage/new-application/` adresinden eklerken:

- **Name:** `NobodyFileManager`
- **Short Description:** `Fast, open-source Windows Explorer alternative built with Rust featuring split panes, FTP/FTPS, built-in archive browsing, media/3D preview pane, WebView2 tabs, and PowerShell.`
- **Official Website:** `https://github.com/afatsumert/NobodyFileManager`
- **License:** `Open Source (MIT)`
- **Platforms:** `Windows`
- **Categories / Alternatives to:** `Windows Explorer`, `Files`, `Total Commander`, `Directory Opus`, `OneCommander`, `WinSCP`
- **Tags:** `file-manager`, `dual-pane`, `tabbed`, `ftp-client`, `archive-manager`, `rust`, `portable`

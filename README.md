# NobodyFileManager

[English](#english) · [Türkçe](#türkçe)

## English

**NobodyFileManager (NFM)** is a Windows file manager written in Rust. Browse local drives, manage FTP files and open web pages from the same window.

- **File browsing** with tabs, split panes, Quick Access, search and list, details or icon views.
- **File management** with inline renaming, multi-selection, drag and drop, folder colors and image thumbnails.
- **FTP and explicit FTPS** with recursive transfers, remote bookmarks and upload conflict choices.
- **WebView2 tabs** with web bookmarks and an option to open published FTP files in a web tab.
- **Integrated PowerShell** with a local HTTPS development server option.
- **English and Turkish UI** via **Settings → Language**. NFM remembers the selection.

### Build on Windows

Install [Rust](https://www.rust-lang.org/tools/install), the Visual Studio C++ build tools and the [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/). NFM links the loader from the [Microsoft.Web.WebView2 NuGet SDK](https://www.nuget.org/packages/Microsoft.Web.WebView2). The build script finds the SDK in the NuGet package cache. If you unpacked it elsewhere, point `WEBVIEW2_SDK_DIR` at its `build/native` folder.

```powershell
cargo build --release
cargo test
```

Run `target/release/nfm.exe`. FTP/FTPS and the local HTTPS helper use Python on PATH. The local HTTPS helper also needs Python’s `cryptography` package.

### Contribute translations

Edit [en.json](locales/en.json) and [tr.json](locales/tr.json). See the [translation guide](locales/README.md) for placeholders, tests and how to try translation changes without rebuilding.

## Türkçe

**NobodyFileManager (NFM)**, Rust ile yazılmış bir Windows dosya yöneticisidir. Yerel disklerde gezinebilir, FTP dosyalarını yönetebilir ve aynı pencereden web sayfaları açabilirsin.

- **Dosya gezinme** için sekmeler, bölünmüş görünüm, Hızlı Erişim, arama ve liste, ayrıntı veya simge görünümü.
- **Dosya yönetimi** için yerinde yeniden adlandırma, çoklu seçim, sürükle-bırak, klasör renkleri ve görsel önizlemeleri.
- **FTP ve Explicit FTPS** ile alt klasörleri de kapsayan aktarımlar, sunucu yer imleri ve yüklemede çakışma seçenekleri.
- **WebView2 sekmeleri** ile web yer imleri ve web sunucusunda yayımlanan FTP dosyalarını tarayıcıda açma.
- **Pencere içi PowerShell** ve yerel HTTPS geliştirme sunucusu.
- **Türkçe ve İngilizce arayüz** için **Ayarlar → Dil**. NFM seçimi hatırlar.

### Windows’ta derleme

[Rust](https://www.rust-lang.org/tools/install), Visual Studio C++ derleme araçları ve [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) kurulu olmalıdır. NFM, [Microsoft.Web.WebView2 NuGet SDK’sındaki](https://www.nuget.org/packages/Microsoft.Web.WebView2) yükleyiciyi bağlar. Derleme betiği SDK’yı NuGet paket önbelleğinde arar. SDK’yı başka bir konuma açtıysan `WEBVIEW2_SDK_DIR` değişkenini paketin `build/native` klasörüne ayarla.

```powershell
cargo build --release
cargo test
```

`target/release/nfm.exe` dosyasını çalıştır. FTP/FTPS ve yerel HTTPS özelliği için Python PATH üzerinde olmalıdır. Yerel HTTPS ayrıca Python’un `cryptography` paketini kullanır.

### Çeviriye katkı

[tr.json](locales/tr.json) ve [en.json](locales/en.json) dosyalarını düzenleyebilirsin. Yer tutucular, testler ve derlemeden çeviri deneme adımları [çeviri rehberinde](locales/README.md) yer alıyor.

## Third-party icons / Üçüncü taraf simgeler

The included Lucide icons retain their original license. / Lucide simgeleri kendi lisanslarıyla dağıtılır. [Lucide license / Lucide lisansı](assets/lucide/LICENSE)

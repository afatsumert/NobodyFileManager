# Translations / Çeviriler

[NFM README](../README.md) · [English catalog](en.json) · [Türkçe katalog](tr.json)

## English

The catalogs are UTF-8 JSON files. Each key identifies a message. Edit the values and keep placeholders such as `{error}`, `{0}` or `{0:08X}` intact. You can move them within the sentence. JSON values use standard escapes such as `\n` for a line break.

To preview edits without a build, copy either JSON file to `%LOCALAPPDATA%/NobodyFileManager/locales` and restart NFM. You can leave out keys you are not editing. Missing keys and entries with changed placeholders fall back to the embedded translations.

For every new feature, put user-facing text in both catalogs. Retrieve simple labels with `i18n::text` and interpolate dynamic text with `i18n::interpolate`. Leave paths, identifiers and protocol values in their original form. Run `cargo test` to check that both catalogs and their placeholders match and source lookups refer to known keys.

Windows dialogs, terminal output and web page contents follow their own language settings.

## Türkçe

Kataloglar UTF-8 kodlamalı JSON dosyalarıdır. Her anahtar bir arayüz metnini tanımlar. Değerleri düzenlerken `{error}`, `{0}` ve `{0:08X}` gibi yer tutucuları koru. Cümle içindeki yerlerini değiştirebilirsin. Satır sonu için `\n` gibi standart JSON kaçış karakterlerini kullan.

Değişiklikleri derlemeden denemek için JSON dosyasını `%LOCALAPPDATA%/NobodyFileManager/locales` klasörüne kopyala ve NFM’i yeniden aç. Yalnızca düzenlediğin anahtarları eklemen yeterli. Eksik anahtarlarda ve yer tutucusu değiştirilen girdilerde uygulamadaki çeviri kullanılır.

Her yeni özelliğin kullanıcıya gösterilen metinlerini iki kataloğa da ekle. Düz etiketler için `i18n::text`, dinamik değerler için `i18n::interpolate` kullan. Yolları, tanımlayıcıları ve protokol değerlerini olduğu gibi bırak. `cargo test` iki kataloğun anahtarlarını, yer tutucularını ve kaynak kodundaki kullanımlarını denetler.

Windows diyalogları, terminal çıktısı ve web sayfası içerikleri kendi dil ayarlarını kullanır.

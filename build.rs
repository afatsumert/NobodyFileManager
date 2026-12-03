use resvg::{tiny_skia, usvg};
use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=assets/app-icon.svg");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    build_webview2();

    let svg = fs::read_to_string("assets/app-icon.svg").expect("assets/app-icon.svg okunamadı");
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).expect("app-icon.svg ayrıştırılamadı");
    let sizes = [16_u32, 24, 32, 48, 64, 128, 256];
    let mut dibs = Vec::with_capacity(sizes.len());
    for &size in &sizes {
        dibs.push((size, render_dib(&tree, size)));
    }

    // Standart 32-bit Win32 .res dosyası oluşturulur ve nfm yürütülebilir dosyasına bağlanır.
    let mut res = Vec::new();
    res.extend_from_slice(&empty_res_header());
    for (index, (_, dib)) in dibs.iter().enumerate() {
        write_resource(&mut res, 3, (index + 1) as u16, dib);
    }
    let group = build_group_icon(&dibs);
    write_resource(&mut res, 14, 1, &group);

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR bulunamadı"));
    let res_path = out_dir.join("app-icon.res");
    fs::write(&res_path, res).expect("app-icon.res yazılamadı");
    println!("cargo:rustc-link-arg-bin=nfm={}", res_path.display());
}

// SVG ağacını istenen boyutta 32-bit BGRA bottom-up Windows simge DIB verisine dönüştürür.
fn build_webview2() {
    println!("cargo:rerun-if-changed=src/webview2.cpp");
    println!("cargo:rerun-if-env-changed=WEBVIEW2_SDK_DIR");
    println!("cargo:rerun-if-env-changed=NUGET_PACKAGES");
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => "x64",
        Ok("x86") => "x86",
        Ok("aarch64") => "arm64",
        _ => panic!("Unsupported WebView2 target architecture"),
    };
    let valid = |native: &PathBuf| {
        native.join("include/WebView2.h").is_file()
            && native.join(arch).join("WebView2LoaderStatic.lib").is_file()
    };
    let native = if let Some(path) = env::var_os("WEBVIEW2_SDK_DIR") {
        Some(PathBuf::from(path))
    } else {
        let packages = env::var_os("NUGET_PACKAGES").map(PathBuf::from)
            .or_else(|| env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join(".nuget/packages")));
        packages.and_then(|packages| {
            let mut versions: Vec<_> = fs::read_dir(packages.join("microsoft.web.webview2")).ok()?
                .filter_map(Result::ok)
                .filter_map(|entry| {
                    let name = entry.file_name();
                    let parts: Vec<u32> = name.to_str()?.split('.')
                        .map(str::parse).collect::<Result<_, _>>().ok()?;
                    let native = entry.path().join("build/native");
                    valid(&native).then_some((parts, native))
                }).collect();
            versions.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            versions.pop().map(|(_, path)| path)
        })
    }.filter(valid).expect(
        "Install the Microsoft.Web.WebView2 NuGet SDK or set WEBVIEW2_SDK_DIR to its build/native directory",
    );
    cc::Build::new().cpp(true).flag("/std:c++17").include(native.join("include"))
        .file("src/webview2.cpp").compile("nfm_webview");
    println!("cargo:rustc-link-search=native={}", native.join(arch).display());
    println!("cargo:rustc-link-lib=static=WebView2LoaderStatic");
    println!("cargo:rustc-link-lib=version");
    println!("cargo:rustc-link-lib=ole32");
}

fn render_dib(tree: &usvg::Tree, size: u32) -> Vec<u8> {
    let mut pixmap = tiny_skia::Pixmap::new(size, size).expect("pixmap oluşturulamadı");
    let svg_size = tree.size();
    let transform = tiny_skia::Transform::from_scale(
        size as f32 / svg_size.width(),
        size as f32 / svg_size.height(),
    );
    resvg::render(tree, transform, &mut pixmap.as_mut());

    let and_stride = ((size + 31) / 32) * 4;
    let and_size = (and_stride * size) as usize;
    let pixel_bytes = (size * size * 4) as usize;
    let mut dib = Vec::with_capacity(40 + pixel_bytes + and_size);

    // BITMAPINFOHEADER (40 bayt)
    dib.extend_from_slice(&40_u32.to_le_bytes());
    dib.extend_from_slice(&(size as i32).to_le_bytes());
    dib.extend_from_slice(&((size * 2) as i32).to_le_bytes());
    dib.extend_from_slice(&1_u16.to_le_bytes());
    dib.extend_from_slice(&32_u16.to_le_bytes());
    dib.extend_from_slice(&0_u32.to_le_bytes());
    dib.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    dib.extend_from_slice(&[0_u8; 16]);

    // Windows simgeleri bottom-up BGRA sırası bekler; premultiplied alfa geri açılır.
    let src = pixmap.data();
    for y in (0..size).rev() {
        let row = (y * size * 4) as usize;
        for x in 0..size {
            let offset = row + (x * 4) as usize;
            let pr = src[offset];
            let pg = src[offset + 1];
            let pb = src[offset + 2];
            let a = src[offset + 3];
            let (r, g, b) = unpremultiply(pr, pg, pb, a);
            dib.extend_from_slice(&[b, g, r, a]);
        }
    }

    dib.resize(40 + pixel_bytes + and_size, 0);
    dib
}

fn unpremultiply(r: u8, g: u8, b: u8, a: u8) -> (u8, u8, u8) {
    if a == 0 {
        return (0, 0, 0);
    }
    if a == 255 {
        return (r, g, b);
    }
    let alpha = u16::from(a);
    let restore = |channel: u8| -> u8 {
        ((u16::from(channel) * 255 + alpha / 2) / alpha).min(255) as u8
    };
    (restore(r), restore(g), restore(b))
}

fn build_group_icon(dibs: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut group = Vec::with_capacity(6 + dibs.len() * 14);
    group.extend_from_slice(&0_u16.to_le_bytes());
    group.extend_from_slice(&1_u16.to_le_bytes());
    group.extend_from_slice(&(dibs.len() as u16).to_le_bytes());
    for (index, (size, dib)) in dibs.iter().enumerate() {
        let dim = if *size >= 256 { 0_u8 } else { *size as u8 };
        group.push(dim);
        group.push(dim);
        group.push(0);
        group.push(0);
        group.extend_from_slice(&1_u16.to_le_bytes());
        group.extend_from_slice(&32_u16.to_le_bytes());
        group.extend_from_slice(&(dib.len() as u32).to_le_bytes());
        group.extend_from_slice(&((index + 1) as u16).to_le_bytes());
    }
    group
}

fn empty_res_header() -> [u8; 32] {
    let mut header = [0_u8; 32];
    header[4..8].copy_from_slice(&32_u32.to_le_bytes());
    header[8..12].copy_from_slice(&[0xFF, 0xFF, 0x00, 0x00]);
    header[12..16].copy_from_slice(&[0xFF, 0xFF, 0x00, 0x00]);
    header
}

fn write_resource(out: &mut Vec<u8>, type_id: u16, name_id: u16, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&32_u32.to_le_bytes());
    out.extend_from_slice(&0xFFFF_u16.to_le_bytes());
    out.extend_from_slice(&type_id.to_le_bytes());
    out.extend_from_slice(&0xFFFF_u16.to_le_bytes());
    out.extend_from_slice(&name_id.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&0x1030_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

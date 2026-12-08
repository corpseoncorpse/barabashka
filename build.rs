//! Embeds the manifest, and a resource file with the program's icon (the ghost on a dark tile) and
//! its name and version, as Task Manager and Explorer show them. The .res file is written here byte
//! by byte, so no resource compiler is needed; the linker takes it as it is.

#[path = "src/ui/ghost.rs"]
mod ghost;

use std::path::Path;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RUSSIAN: u16 = 0x0419;
const UNICODE: u16 = 1200;
const SIZES: [i32; 8] = [16, 20, 24, 32, 40, 48, 64, 128];

fn main() {
    // The manifest makes the process per-monitor DPI aware (coordinates are physical pixels)
    // and gives the tray menu the Windows 11 theme.
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=src/ui/ghost.rs");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{dir}\\app.manifest");

    let out = std::env::var("OUT_DIR").unwrap();
    let path = Path::new(&out).join("barabashka.res");
    std::fs::write(&path, resources()).unwrap();
    println!("cargo:rustc-link-arg-bins={}", path.display());
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn pad(bytes: &mut Vec<u8>) {
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
}

/// One entry of a .res file, with numeric type and name.
fn resource(kind: u16, name: u16, flags: u16, data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend((data.len() as u32).to_le_bytes());
    bytes.extend(32u32.to_le_bytes()); // header size
    bytes.extend([0xFF, 0xFF]);
    bytes.extend(kind.to_le_bytes());
    bytes.extend([0xFF, 0xFF]);
    bytes.extend(name.to_le_bytes());
    bytes.extend(0u32.to_le_bytes()); // data version
    bytes.extend(flags.to_le_bytes());
    bytes.extend(RUSSIAN.to_le_bytes());
    bytes.extend(0u32.to_le_bytes()); // version
    bytes.extend(0u32.to_le_bytes()); // characteristics
    bytes.extend(data);
    pad(&mut bytes);
    bytes
}

fn resources() -> Vec<u8> {
    // A .res file starts with an empty entry.
    let mut file = resource(0, 0, 0, &[]);
    let mut group = Vec::new();
    group.extend([0, 0, 1, 0]);
    group.extend((SIZES.len() as u16).to_le_bytes());
    for (i, &size) in SIZES.iter().enumerate() {
        let image = icon_image(size);
        let id = i as u16 + 1;
        let side = if size >= 256 { 0 } else { size as u8 };
        group.extend([side, side, 0, 0]);
        group.extend(1u16.to_le_bytes());
        group.extend(32u16.to_le_bytes());
        group.extend((image.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
        file.extend(resource(RT_ICON, id, 0x1010, &image));
    }
    // The first icon group is the program's icon.
    file.extend(resource(RT_GROUP_ICON, 1, 0x1030, &group));
    file.extend(resource(RT_VERSION, 1, 0x0030, &version()));
    file
}

/// The ghost, three quarters of the size, on a dark rounded tile; straight ARGB, top row first.
fn tile(size: i32) -> Vec<u32> {
    let inner = (size * 3 / 4).max(1);
    let ghost = ghost::pixels(inner, false);
    let offset = (size - inner) / 2;
    let radius = size as f32 * 0.22;
    let mut pixels = vec![0u32; (size * size) as usize];
    for y in 0..size {
        for x in 0..size {
            // Coverage of the rounded square, by distance from the corner's centre.
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let cx = fx.clamp(radius, size as f32 - radius);
            let cy = fy.clamp(radius, size as f32 - radius);
            let distance = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            let coverage = (radius - distance + 0.5).clamp(0.0, 1.0);
            let back = ((coverage * 255.0) as u32) << 24 | 0x2B_2B30;
            let (gx, gy) = (x - offset, y - offset);
            let front = if (0..inner).contains(&gx) && (0..inner).contains(&gy) { ghost[(gy * inner + gx) as usize] } else { 0 };
            pixels[(y * size + x) as usize] = over(front, back);
        }
    }
    pixels
}

/// Straight-alpha `front` over `back`.
fn over(front: u32, back: u32) -> u32 {
    let (fa, ba) = ((front >> 24) as f32 / 255.0, (back >> 24) as f32 / 255.0);
    let alpha = fa + ba * (1.0 - fa);
    if alpha <= 0.0 {
        return 0;
    }
    let channel = |shift: u32| {
        let (f, b) = (((front >> shift) & 0xFF) as f32, ((back >> shift) & 0xFF) as f32);
        (((f * fa + b * ba * (1.0 - fa)) / alpha).round() as u32).min(255) << shift
    };
    ((alpha * 255.0).round() as u32) << 24 | channel(16) | channel(8) | channel(0)
}

/// One icon image: a 32-bit bitmap, bottom row first, with an empty AND mask.
fn icon_image(size: i32) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend(40u32.to_le_bytes());
    bytes.extend(size.to_le_bytes());
    bytes.extend((size * 2).to_le_bytes()); // colour and mask
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(32u16.to_le_bytes());
    bytes.extend([0u8; 24]); // no compression, sizes and palette unused
    let pixels = tile(size);
    for y in (0..size).rev() {
        for x in 0..size {
            bytes.extend(pixels[(y * size + x) as usize].to_le_bytes());
        }
    }
    let mask_row = ((size + 31) / 32 * 4) as usize;
    bytes.extend(vec![0u8; mask_row * size as usize]);
    bytes
}

/// A node of the version resource: key, value, children, each part on a 4-byte boundary.
fn node(key: &str, value: &[u8], text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = vec![0, 0];
    let value_length = if text { value.len() / 2 } else { value.len() };
    bytes.extend((value_length as u16).to_le_bytes());
    bytes.extend(u16::from(text).to_le_bytes());
    bytes.extend(wide(key));
    pad(&mut bytes);
    bytes.extend(value);
    for child in children {
        pad(&mut bytes);
        bytes.extend(child);
    }
    let length = bytes.len() as u16;
    bytes[0..2].copy_from_slice(&length.to_le_bytes());
    bytes
}

fn version() -> Vec<u8> {
    let text = std::env::var("CARGO_PKG_VERSION").unwrap();
    let parts: Vec<u32> = text.split('.').map(|p| p.parse().unwrap_or(0)).collect();
    let part = |i: usize| parts.get(i).copied().unwrap_or(0);
    let (high, low) = (part(0) << 16 | part(1), part(2) << 16);
    let mut fixed = Vec::new();
    for value in [0xFEEF_04BD, 0x0001_0000, high, low, high, low, 0x3F, 0, 0x0004_0004, 1, 0, 0, 0u32] {
        fixed.extend(value.to_le_bytes());
    }
    let strings: Vec<Vec<u8>> = [
        ("FileDescription", "Barabashka"),
        ("ProductName", "Barabashka"),
        ("FileVersion", text.as_str()),
        ("ProductVersion", text.as_str()),
        ("InternalName", "barabashka"),
        ("OriginalFilename", "barabashka.exe"),
    ]
    .iter()
    .map(|(key, value)| node(key, &wide(value), true, &[]))
    .collect();
    let table = node(&format!("{RUSSIAN:04X}{UNICODE:04X}"), &[], true, &strings);
    let string_info = node("StringFileInfo", &[], true, &[table]);
    let mut translation = RUSSIAN.to_le_bytes().to_vec();
    translation.extend(UNICODE.to_le_bytes());
    let var = node("Translation", &translation, false, &[]);
    let var_info = node("VarFileInfo", &[], true, &[var]);
    node("VS_VERSION_INFO", &fixed, false, &[string_info, var_info])
}

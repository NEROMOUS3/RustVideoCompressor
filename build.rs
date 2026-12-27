use std::{env, fs, path::PathBuf};

fn word(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn dword(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn put_word(bytes: &mut Vec<u8>, value: u16) {
    bytes.extend(value.to_le_bytes());
}

fn put_dword(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend(value.to_le_bytes());
}

// A Windows .res record with ordinal type and name.
fn resource(bytes: &mut Vec<u8>, kind: u16, id: u16, data: &[u8], flags: u16, lang: u16) {
    put_dword(bytes, data.len() as u32);
    put_dword(bytes, 32);
    for value in [0xffff, kind, 0xffff, id] { put_word(bytes, value); }
    put_dword(bytes, 0);
    put_word(bytes, flags);
    put_word(bytes, lang);
    put_dword(bytes, 0);
    put_dword(bytes, 0);
    bytes.extend(data);
    while bytes.len() % 4 != 0 { bytes.push(0); }
}

fn main() {
    slint_build::compile("ui/app-window.slint").unwrap();
    println!("cargo:rerun-if-changed=assets/icons/compressor.ico");
    println!("cargo:rerun-if-changed=build.rs");

    let icon = fs::read("assets/icons/compressor.ico").expect("Cannot read application icon");
    assert_eq!(word(&icon, 2), 1, "Expected an ICO file");
    let count = word(&icon, 4);
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut resources = Vec::new();
    resource(&mut resources, 0, 0, &[], 0, 0);
    let mut group = icon[..6].to_vec();
    let mut largest = (0, 0, 0);

    for index in 0..count {
        let entry = 6 + usize::from(index) * 16;
        let size = dword(&icon, entry + 8) as usize;
        let offset = dword(&icon, entry + 12) as usize;
        let image = &icon[offset..offset + size];
        let id = index + 1;
        resource(&mut resources, 3, id, image, 0x1030, 0x0409);
        group.extend(&icon[entry..entry + 12]);
        put_word(&mut group, id);
        let dimension = if icon[entry] == 0 { 256 } else { usize::from(icon[entry]) };
        if dimension > largest.0 { largest = (dimension, offset, size); }
    }
    resource(&mut resources, 14, 1, &group, 0x1030, 0x0409);

    // Convert the largest 32-bit DIB to top-down RGBA for the window icon.
    let (dimension, offset, _) = largest;
    assert_eq!(word(&icon, offset + 14), 32);
    let pixels = offset + 40;
    let mut rgba = Vec::with_capacity(dimension * dimension * 4);
    for y in (0..dimension).rev() {
        for x in 0..dimension {
            let p = pixels + (y * dimension + x) * 4;
            rgba.extend([icon[p + 2], icon[p + 1], icon[p], icon[p + 3]]);
        }
    }
    fs::write(out.join("icon.rgba"), rgba).unwrap();
    fs::write(out.join("icon-size.txt"), dimension.to_string()).unwrap();

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let res = out.join("application-icon.res");
        fs::write(&res, resources).unwrap();
        if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rustc-link-arg-bins={}", res.display());
        } else {
            let object = out.join("application-icon.o");
            let status = std::process::Command::new("windres")
                .arg("-i").arg(&res).arg("-O").arg("coff")
                .arg("-o").arg(&object).status().expect("GNU Windows builds require windres");
            assert!(status.success(), "windres failed");
            println!("cargo:rustc-link-arg-bins={}", object.display());
        }
    }
}

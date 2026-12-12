// Shared release identity for Windows resources and the installer generator.
const METADATA: &[(&str, &str, &str)] = &[
    ("CompanyName", "SOULSNIP_PUBLISHER", "SoulFlux Studios"),
    ("ProductName", "SOULSNIP_NAME", "Soul Snip"),
    ("InternalName", "SOULSNIP_INTERNAL_NAME", "soulsnip"),
    ("OriginalFilename", "SOULSNIP_BINARY_NAME", "soulsnip.exe"),
    ("FileDescription", "SOULSNIP_DESCRIPTION", "Soul Snip screen capture and annotation tool"),
    (
        "LegalCopyright",
        "SOULSNIP_COPYRIGHT",
        "Copyright (c) 2026 SoulFlux Studios. MIT OR Apache-2.0 License.",
    ),
];

fn synthesize_icon_rgba(dim: u32) -> Vec<u8> {
    let d = dim.max(8) as usize;
    let px_scale = d as f32;
    let mut rgba = vec![0u8; d * d * 4];

    for y in 0..d {
        let v = (y as f32 + 0.5) / px_scale;
        let py = v - 0.5;
        for x in 0..d {
            let u = (x as f32 + 0.5) / px_scale;
            let px = u - 0.5;

            // Rounded squircle tile SDF
            let half = 0.455_f32;
            let corner_r = 0.115_f32;
            let qx = px.abs() - (half - corner_r);
            let qy = py.abs() - (half - corner_r);
            let sdf_box = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - corner_r;
            let sdf_box_px = sdf_box * px_scale;
            let tile_alpha = (0.5 - sdf_box_px).clamp(0.0, 1.0);
            if tile_alpha <= 0.0 {
                continue;
            }

            let diag_t = ((u + v) * 0.5).clamp(0.0, 1.0);

            // Studio slate fill
            let mut r = 24.0 * (1.0 - diag_t) + 13.0 * diag_t;
            let mut g = 30.0 * (1.0 - diag_t) + 17.0 * diag_t;
            let mut b = 45.0 * (1.0 - diag_t) + 27.0 * diag_t;

            // Luminous indigo-sky rim so the icon pops on both dark and light taskbars
            let rim_width_px = (px_scale * 0.06).max(1.15);
            let rim_cov = (sdf_box_px + rim_width_px).clamp(0.0, 1.0);
            let rim_r = 88.0 * (1.0 - diag_t) + 99.0 * diag_t;
            let rim_g = 172.0 * (1.0 - diag_t) + 102.0 * diag_t;
            let rim_b = 252.0 * (1.0 - diag_t) + 241.0 * diag_t;
            r = r * (1.0 - rim_cov) + rim_r * rim_cov;
            g = g * (1.0 - rim_cov) + rim_g * rim_cov;
            b = b * (1.0 - rim_cov) + rim_b * rim_cov;

            // Four corner viewfinder crop brackets
            let ax = px.abs();
            let ay = py.abs();
            let b_outer = 0.335_f32;
            let b_len = 0.105_f32;
            let b_thick = (0.044_f32).max(1.05 / px_scale);
            let in_h_arm = (b_outer - b_len..=b_outer).contains(&ax)
                && (b_outer - b_thick..=b_outer).contains(&ay);
            let in_v_arm = (b_outer - b_thick..=b_outer).contains(&ax)
                && (b_outer - b_len..=b_outer).contains(&ay);
            if in_h_arm || in_v_arm {
                r = 175.0;
                g = 216.0;
                b = 255.0;
            }

            // Central optical lens ring
            let dist = px.hypot(py);
            let ring_outer = 0.232_f32;
            let ring_inner = 0.118_f32;
            let outer_cov = (0.5 - (dist - ring_outer) * px_scale).clamp(0.0, 1.0);
            let inner_cut = (0.5 - (ring_inner - dist) * px_scale).clamp(0.0, 1.0);
            let ring_cov = outer_cov * inner_cut;
            if ring_cov > 0.0 {
                let lr = 56.0 * (1.0 - diag_t) + 99.0 * diag_t;
                let lg = 189.0 * (1.0 - diag_t) + 102.0 * diag_t;
                let lb = 248.0 * (1.0 - diag_t) + 241.0 * diag_t;
                r = r * (1.0 - ring_cov) + lr * ring_cov;
                g = g * (1.0 - ring_cov) + lg * ring_cov;
                b = b * (1.0 - ring_cov) + lb * ring_cov;
            }

            // Bright aperture center
            let core_r = 0.082_f32;
            let core_cov = (0.5 - (dist - core_r) * px_scale).clamp(0.0, 1.0);
            if core_cov > 0.0 {
                r = r * (1.0 - core_cov) + 244.0 * core_cov;
                g = g * (1.0 - core_cov) + 248.0 * core_cov;
                b = b * (1.0 - core_cov) + 255.0 * core_cov;
            }

            // Subtle top-left lens specular glint
            let glint_dist = (px + 0.095).hypot(py + 0.095);
            let glint_cov = ((0.5 - (glint_dist - 0.028) * px_scale).clamp(0.0, 1.0)) * 0.65;
            if glint_cov > 0.0 {
                r = r * (1.0 - glint_cov) + 255.0 * glint_cov;
                g = g * (1.0 - glint_cov) + 255.0 * glint_cov;
                b = b * (1.0 - glint_cov) + 255.0 * glint_cov;
            }

            let idx = (y * d + x) * 4;
            rgba[idx] = r.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 1] = g.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 2] = b.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 3] = (tile_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    rgba
}

#[cfg(windows)]
fn write_multi_size_ico(path: &std::path::Path) {
    let sizes: &[u32] = &[16, 24, 32, 48, 64, 256];
    let mut payloads: Vec<(u32, Vec<u8>)> = Vec::with_capacity(sizes.len());

    for &dim in sizes {
        let d = dim as usize;
        let rgba = synthesize_icon_rgba(dim);
        let xor_bytes_len = d * d * 4;
        let mask_stride = d.div_ceil(32) * 4;
        let and_bytes_len = mask_stride * d;
        let mut dib = Vec::with_capacity(40 + xor_bytes_len + and_bytes_len);

        // BITMAPINFOHEADER (40 bytes, biHeight = 2 * dim for XOR + AND mask)
        dib.extend_from_slice(&40u32.to_le_bytes());
        dib.extend_from_slice(&(dim as i32).to_le_bytes());
        dib.extend_from_slice(&((dim * 2) as i32).to_le_bytes());
        dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
        dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
        dib.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
        dib.extend_from_slice(&((xor_bytes_len + and_bytes_len) as u32).to_le_bytes());
        dib.extend_from_slice(&0i32.to_le_bytes());
        dib.extend_from_slice(&0i32.to_le_bytes());
        dib.extend_from_slice(&0u32.to_le_bytes());
        dib.extend_from_slice(&0u32.to_le_bytes());

        // Bottom-up 32-bit BGRA XOR bitmap
        for y in (0..d).rev() {
            for x in 0..d {
                let idx = (y * d + x) * 4;
                dib.push(rgba[idx + 2]); // B
                dib.push(rgba[idx + 1]); // G
                dib.push(rgba[idx]); // R
                dib.push(rgba[idx + 3]); // A
            }
        }

        // Bottom-up 1-bpp AND mask (1 = fully transparent)
        for y in (0..d).rev() {
            let mut row = vec![0u8; mask_stride];
            for x in 0..d {
                let a = rgba[(y * d + x) * 4 + 3];
                if a == 0 {
                    row[x / 8] |= 1u8 << (7 - (x % 8));
                }
            }
            dib.extend_from_slice(&row);
        }

        payloads.push((dim, dib));
    }

    let count = payloads.len() as u16;
    let mut ico = Vec::new();
    ico.extend_from_slice(&0u16.to_le_bytes()); // Reserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // Type = 1 (.ico)
    ico.extend_from_slice(&count.to_le_bytes());

    let mut offset = 6u32 + (payloads.len() as u32) * 16;
    for (dim, dib) in &payloads {
        let w_byte = if *dim >= 256 { 0u8 } else { *dim as u8 };
        ico.push(w_byte);
        ico.push(w_byte);
        ico.push(0); // Color count
        ico.push(0); // Reserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // Planes
        ico.extend_from_slice(&32u16.to_le_bytes()); // BitCount
        ico.extend_from_slice(&(dib.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += dib.len() as u32;
    }

    for (_, dib) in &payloads {
        ico.extend_from_slice(dib);
    }

    std::fs::write(path, ico).expect("Write generated SoulSnip .ico into OUT_DIR");
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    for &(_, key, value) in METADATA {
        println!("cargo:rustc-env={key}={value}");
    }
    #[cfg(windows)]
    {
        let out_dir = std::path::PathBuf::from(
            std::env::var_os("OUT_DIR").expect("Cargo OUT_DIR must be set"),
        );
        let ico_path = out_dir.join("soulsnip.ico");
        write_multi_size_ico(&ico_path);
        let ico_path_str = ico_path.to_str().expect("OUT_DIR icon path must be valid UTF-8");

        let version = std::env::var("CARGO_PKG_VERSION").expect("Cargo package version");
        let parts: Vec<u16> = version
            .split('.')
            .map(|part| part.parse().expect("Windows releases require a numeric X.Y.Z version"))
            .collect();
        assert_eq!(parts.len(), 3, "Windows releases require X.Y.Z");
        let numeric_version =
            (u64::from(parts[0]) << 48) | (u64::from(parts[1]) << 32) | (u64::from(parts[2]) << 16);
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon(ico_path_str);
        for &(field, _, value) in METADATA {
            resource.set(field, value);
        }
        resource
            .set("FileVersion", &format!("{version}.0"))
            .set("ProductVersion", &format!("{version}.0"))
            .set_version_info(winresource::VersionInfo::FILEVERSION, numeric_version)
            .set_version_info(winresource::VersionInfo::PRODUCTVERSION, numeric_version)
            .compile()
            .expect("Compile Windows VERSIONINFO using the installed Windows SDK");
    }
}

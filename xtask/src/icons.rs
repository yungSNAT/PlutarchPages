//! `cargo xtask icons`: regenerate the app icons from `assets/app-icon/pdfcraft.svg` and the
//! Windows PDF file icon from `assets/app-icon/pdfcraft-document.svg`. Both are master vectors.
//!
//! Needs resvg on PATH (`brew install resvg` or `cargo install resvg`); on macOS, iconutil also
//! writes the .icns. The outputs are committed, so building and packaging never need these tools.
//! After running it, update the sha256 values in ATTRIBUTION.toml, then `cargo xtask assets --write`.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, bail};

use crate::gates::{self, PrivateDir};

const ID: &str = "ai.storyteller.pdfcraft";
/// Linux hicolor sizes (full bleed; hicolor/256x256 is also the runtime icon on Windows and Linux).
const HICOLOR: [u32; 8] = [16, 24, 32, 48, 64, 128, 256, 512];
/// Windows .ico entries, PNG-compressed.
const ICO: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 128, 256];
/// macOS iconset base sizes; each also gets an @2x entry.
const ICNS: [u32; 5] = [16, 32, 128, 256, 512];

pub fn run(args: &[String]) -> anyhow::Result<()> {
    if let Some(arg) = args.first() {
        bail!("unexpected argument `{arg}` (usage: cargo xtask icons)");
    }
    let resvg = on_path("resvg").then_some(Path::new("resvg"));
    let iconutil = on_path("iconutil").then_some(Path::new("iconutil"));
    run_with(&gates::root().join("assets/app-icon"), resvg, iconutil)
}

fn run_with(dir: &Path, resvg: Option<&Path>, iconutil: Option<&Path>) -> anyhow::Result<()> {
    let Some(resvg) = resvg else {
        bail!("resvg not found (brew install resvg)");
    };
    let svg = dir.join("pdfcraft.svg");
    let tmp = PrivateDir::new("pdfcraft-icons")?;

    // The master is a full-bleed 512 tile (rx=112): right for Windows and Linux. macOS icons
    // follow Apple's grid instead: an 824 px body centred on a transparent 1024 canvas.
    let mac = tmp.path().join("macos.svg");
    fs::write(&mac, mac_svg(&svg)).with_context(|| format!("write {}", mac.display()))?;

    // 1024 px PNG on Apple's grid (also the runtime Dock icon on macOS, see apps/pdfcraft/src/main.rs).
    render(resvg, &mac, 1024, &dir.join("pdfcraft-1024.png"))?;

    for s in HICOLOR {
        let apps = dir.join(format!("hicolor/{s}x{s}/apps"));
        fs::create_dir_all(&apps).with_context(|| format!("create {}", apps.display()))?;
        render(resvg, &svg, s, &apps.join(format!("{ID}.png")))?;
    }
    let scalable = dir.join("hicolor/scalable/apps");
    fs::create_dir_all(&scalable).with_context(|| format!("create {}", scalable.display()))?;
    fs::copy(&svg, scalable.join(format!("{ID}.svg"))).context("copy the scalable icon")?;

    // The document icon has its own resource in pdfcraft.exe; the app icon remains the
    // first/default icon.
    for name in ["pdfcraft", "pdfcraft-document"] {
        let mut pngs = Vec::with_capacity(ICO.len());
        for s in ICO {
            let png = tmp.path().join(format!("{name}-{s}.png"));
            render(resvg, &dir.join(format!("{name}.svg")), s, &png)?;
            pngs.push(fs::read(&png).with_context(|| format!("read {}", png.display()))?);
        }
        let ico = dir.join(format!("{name}.ico"));
        fs::write(&ico, ico_bytes(&pngs)?).with_context(|| format!("write {}", ico.display()))?;
    }

    if let Some(iconutil) = iconutil {
        let set = tmp.path().join("pdfcraft.iconset");
        fs::create_dir_all(&set).with_context(|| format!("create {}", set.display()))?;
        for s in ICNS {
            render(resvg, &mac, s, &set.join(format!("icon_{s}x{s}.png")))?;
            render(resvg, &mac, s * 2, &set.join(format!("icon_{s}x{s}@2x.png")))?;
        }
        let icns = dir.join("pdfcraft.icns");
        let status = Command::new(iconutil).arg("-c").arg("icns").arg("-o").arg(&icns).arg(&set).status().context("run iconutil")?;
        if !status.success() {
            bail!("iconutil failed ({status})");
        }
    } else {
        eprintln!("warning: iconutil not found (macOS only); pdfcraft.icns not regenerated");
    }
    println!("icons written to {}", dir.display());
    Ok(())
}

/// The 1024 canvas that places the master on Apple's icon grid.
fn mac_svg(master: &Path) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" viewBox=\"0 0 1024 1024\">\n\
         <image x=\"100\" y=\"100\" width=\"824\" height=\"824\" xlink:href=\"{}\"/>\n\
         </svg>\n",
        master.display()
    )
}

fn render(resvg: &Path, src: &Path, size: u32, out: &Path) -> anyhow::Result<()> {
    let size = size.to_string();
    let status = Command::new(resvg).args(["-w", &size, "-h", &size]).arg(src).arg(out).stdin(Stdio::null()).status().context("run resvg")?;
    if !status.success() {
        bail!("resvg failed on {} at {size} px ({status})", src.display());
    }
    Ok(())
}

/// An .ico holding each PNG as is: a 6-byte header, a 16-byte directory entry per image, then
/// the PNGs in order. Width and height come from each PNG's IHDR; 256 is written as 0.
fn ico_bytes(pngs: &[Vec<u8>]) -> anyhow::Result<Vec<u8>> {
    let count = u16::try_from(pngs.len()).context("too many images for one .ico")?;
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    let mut offset = 6 + 16 * u32::from(count);
    for png in pngs {
        let (Some(w), Some(h)) = (png.get(16..20), png.get(20..24)) else {
            bail!("a rendered PNG is too short to hold its IHDR");
        };
        let w = u32::from_be_bytes(w.try_into()?);
        let h = u32::from_be_bytes(h.try_into()?);
        let len = u32::try_from(png.len()).context("PNG too large for an .ico")?;
        // The low byte, as the format stores 256 as 0.
        out.extend_from_slice(&[w.to_le_bytes()[0], h.to_le_bytes()[0], 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes()); // colour planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset = offset.checked_add(len).context(".ico larger than 4 GiB")?;
    }
    for png in pngs {
        out.extend_from_slice(png);
    }
    Ok(out)
}

/// Whether `name` is an executable file in a PATH folder. On Windows only `name.exe` counts,
/// because that is the only file `Command::new(name)` runs.
fn on_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else { return false };
    let file = if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() };
    std::env::split_paths(&path).any(|dir| is_executable(&dir.join(&file)))
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use craft_image_codecs::{ChannelLayout, SampleType};

    use super::*;

    /// The project palette, as `#RRGGBB` writes it.
    const PALETTE: [u32; 14] =
        [0x000000, 0xe5e4e2, 0xffd32a, 0x9b7735, 0x005eb8, 0xe7162f, 0x66023c, 0x990024, 0x0f4b32, 0x2a2727, 0x5b5b63, 0xa8a8b4, 0x702963, 0x602f6b];
    /// The 8 colours `packaging/macos/dmg/generate.py` puts in `background.tiff`.
    const INSTALLER_PALETTE: [u32; 8] = [0x000000, 0x2a2727, 0x5b5b63, 0xa8a8b4, 0xe5e4e2, 0x9b7735, 0xffd32a, 0x66023c];

    /// Values of colour-bearing SVG attributes that aren't `none` or a strict `#RRGGBB` palette
    /// hex, plus any `<style>` element, `style` attribute, `opacity` attribute or `<filter>`.
    fn svg_colours_outside_palette(svg: &str) -> Vec<String> {
        let mut bad = Vec::new();
        for forbidden in ["<style", "<filter", "opacity"] {
            if svg.contains(forbidden) {
                bad.push(forbidden.to_owned());
            }
        }
        let in_palette =
            |c: &str| c.len() == 6 && c.bytes().all(|b| b.is_ascii_hexdigit()) && u32::from_str_radix(c, 16).is_ok_and(|c| PALETTE.contains(&c));
        let bytes = svg.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if let Some(eq) = bytes[i..].iter().position(|&b| b == b'=') {
                let eq_pos = i + eq;
                let before = svg[..eq_pos].trim_end();
                let attr = before.rsplit(|c: char| c.is_ascii_whitespace() || c == '<' || c == '/').next().unwrap_or("");
                let rest = svg[eq_pos + 1..].trim_start();
                let Some(quote) = rest.chars().next().filter(|&c| c == '"' || c == '\'') else {
                    i = eq_pos + 1;
                    continue;
                };
                let after = &rest[1..];
                let Some(end) = after.find(quote) else { break };
                let value = &after[..end];
                let is_colour = matches!(attr, "fill" | "stroke" | "color" | "stop-color" | "flood-color" | "lighting-color" | "solid-color");
                if attr == "style" || (is_colour && value != "none" && !value.strip_prefix('#').is_some_and(in_palette)) {
                    bad.push(value.to_owned());
                }
                i = eq_pos + 1 + (rest.len() - after.len()) + end + 1;
            } else {
                break;
            }
        }
        bad
    }

    #[test]
    fn a_drawing_cannot_hide_a_colour_from_the_palette_check() {
        let svg = r##"<g n=1 fill="none" stroke='white'><path fill = "#fff" style='fill:#ffffff'/><path fill="#+00000" stroke="#E4E3E1"/><path fill="#E5E4E2" opacity="0.5"/></g>"##;
        assert_eq!(svg_colours_outside_palette(svg), ["opacity", "white", "#fff", "fill:#ffffff", "#+00000", "#E4E3E1"]);
        assert!(svg_colours_outside_palette("<svg><style>.a{fill:red}</style></svg>").contains(&"<style".to_owned()));
        assert!(svg_colours_outside_palette(r##"<g fill="#E5E4E2"##).is_empty());
    }

    /// Whether a visible pixel at `x`, `y` can't come from palette colours. Edges may blend 2
    /// palette colours, but no blend exceeds platinum in green or blue, and a flat opaque interior
    /// pixel must match a palette colour exactly.
    fn outside_palette(rgba: &[u8], side: usize, x: usize, y: usize) -> bool {
        let at = |x: usize, y: usize| <[u8; 4]>::try_from(&rgba[4 * (y * side + x)..][..4]).expect("rgba pixel bounds");
        let p @ [r, g, b, a] = at(x, y);
        if a == 0 {
            return false;
        }
        let inside = (1..side - 1).contains(&x) && (1..side - 1).contains(&y);
        let flat = a == 255 && inside && [at(x - 1, y), at(x + 1, y), at(x, y - 1), at(x, y + 1)] == [p; 4];
        g > 0xe4 || b > 0xe2 || (flat && !PALETTE.contains(&u32::from_be_bytes([0, r, g, b])))
    }

    #[test]
    fn the_document_icon_keeps_to_the_palette() {
        let dir = gates::root().join("assets/app-icon");
        let svg = fs::read_to_string(dir.join("pdfcraft-document.svg")).expect("read document svg");
        assert_eq!(svg_colours_outside_palette(&svg), Vec::<String>::new());

        let ico = fs::read(dir.join("pdfcraft-document.ico")).expect("read document ico");
        assert_eq!(ico.get(..4), Some(&[0, 0, 1, 0][..]), "ICO magic");
        let count = usize::from(u16::from_le_bytes(ico[4..6].try_into().expect("ICO count")));
        assert_eq!(count, ICO.len(), "ICO entry count");
        let field = |at: usize| u32::from_le_bytes(ico[at..at + 4].try_into().expect("ICO field")) as usize;
        let mut sizes = BTreeSet::new();
        for i in 0..count {
            let (len, offset) = (field(6 + 16 * i + 8), field(6 + 16 * i + 12));
            let end = offset.checked_add(len).expect("ICO slice end");
            let slice = ico.get(offset..end).expect("ICO entry bounds");
            let image = craft_image_codecs::decode(slice).expect("decode ICO image");
            assert_eq!(image.width(), image.height(), "square icon entry");
            let size = image.width();
            sizes.insert(size);
            let rgba = image.convert(ChannelLayout::Rgba, SampleType::U8).into_data();
            let side = size as usize;
            let outside = (0..side * side).filter(|i| outside_palette(&rgba, side, i % side, i / side)).count();
            assert_eq!(outside, 0, "pixels outside the palette at {size} px");
        }
        assert_eq!(sizes, ICO.into_iter().collect::<BTreeSet<_>>());
    }

    /// An indexed TIFF with 8-bit single-sample entries, no extra samples or sub-IFDs, and every
    /// full 16-bit colour-map triplet in `INSTALLER_PALETTE` answers for every rendered pixel.
    #[test]
    fn the_macos_installer_picture_keeps_to_the_palette() {
        let dir = gates::root().join("packaging/macos/dmg");
        let svg = fs::read_to_string(dir.join("background.svg")).expect("read installer svg");
        assert_eq!(svg_colours_outside_palette(&svg), Vec::<String>::new());
        let app_svg = fs::read_to_string(gates::root().join("assets/app-icon/pdfcraft.svg")).expect("read linked app svg");
        assert_eq!(svg_colours_outside_palette(&app_svg), Vec::<String>::new());

        let tiff = fs::read(dir.join("background.tiff")).expect("read background.tiff");
        assert_eq!(tiff.get(..4), Some(&b"II*\0"[..]), "little-endian TIFF");
        let short = |at: usize| u16::from_le_bytes(tiff.get(at..at + 2).expect("TIFF u16").try_into().expect("u16 len"));
        let long = |at: usize| u32::from_le_bytes(tiff.get(at..at + 4).expect("TIFF u32").try_into().expect("u32 len")) as usize;
        let inline_or_offset = |entry: usize, expected_type: u16| -> u16 {
            assert_eq!(short(entry + 2), expected_type, "TIFF tag {} type", short(entry));
            assert_eq!(long(entry + 4), 1, "TIFF tag {} count", short(entry));
            short(entry + 8)
        };
        let mut seen = BTreeSet::new();
        let mut pages = 0;
        let mut ifd = long(4);
        while ifd != 0 {
            assert!(seen.insert(ifd), "cyclic TIFF IFD at {ifd}");
            let entries = usize::from(short(ifd));
            let tags: Vec<(u16, usize)> = (0..entries).map(|i| ifd + 2 + 12 * i).map(|at| (short(at), at)).collect();
            let find = |tag: u16| tags.iter().find(|&&(t, _)| t == tag).map(|&(_, at)| at);
            assert!(find(330).is_none(), "unexpected SubIFDs on page {pages}");
            assert!(find(338).is_none(), "unexpected ExtraSamples on page {pages}");
            assert_eq!(inline_or_offset(find(258).expect("BitsPerSample"), 3), 8, "8-bit indexed page {pages}");
            assert_eq!(inline_or_offset(find(262).expect("PhotometricInterpretation"), 3), 3, "palette page {pages}");
            // SamplesPerPixel defaults to 1 in TIFF 6.0 when omitted.
            assert_eq!(find(277).map_or(1, |at| inline_or_offset(at, 3)), 1, "1 sample/px page {pages}");
            let map_entry = find(320).expect("ColorMap tag");
            assert_eq!(short(map_entry + 2), 3, "ColorMap type SHORT");
            assert_eq!(long(map_entry + 4), 768, "ColorMap count 3*256");
            let map = long(map_entry + 8);
            for i in 0..256 {
                let channels = [0, 256, 512].map(|plane| {
                    let v = short(map + 2 * (plane + i));
                    let hi = (v >> 8) as u8;
                    let lo = (v & 0xff) as u8;
                    assert!(lo == 0 || lo == hi, "non-uniform 16-bit ColorMap entry 0x{v:04x} at {i}");
                    hi
                });
                let colour = u32::from_be_bytes([0, channels[0], channels[1], channels[2]]);
                assert!(INSTALLER_PALETTE.contains(&colour), "#{colour:06X} on page {pages}");
            }
            pages += 1;
            ifd = long(ifd + 2 + 12 * entries);
        }
        assert_eq!(pages, 2, "the 1x and 2x pictures");
    }

    /// A PNG signature and IHDR claiming `w` x `h`, padded with `extra` bytes.
    fn png(w: u32, h: u32, extra: u8) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&h.to_be_bytes());
        b.extend(std::iter::repeat_n(extra, usize::from(extra)));
        b
    }

    /// The bytes the retired packaging/icons.sh wrote (its embedded Python's struct packing,
    /// "<HHH" then "<BBBBHHII" per image), for a 16 px PNG followed by a 256 px PNG.
    #[test]
    fn ico_matches_the_retired_script_byte_for_byte() {
        let small = png(16, 16, 3);
        let large = png(256, 256, 5);
        let got = ico_bytes(&[small.clone(), large.clone()]).unwrap();
        let mut want = vec![0, 0, 1, 0, 2, 0];
        want.extend_from_slice(&[16, 16, 0, 0, 1, 0, 32, 0, 27, 0, 0, 0, 38, 0, 0, 0]);
        want.extend_from_slice(&[0, 0, 0, 0, 1, 0, 32, 0, 29, 0, 0, 0, 65, 0, 0, 0]);
        want.extend_from_slice(&small);
        want.extend_from_slice(&large);
        assert_eq!(got, want);
    }

    #[test]
    fn ico_refuses_a_png_without_an_ihdr() {
        let err = ico_bytes(&[b"\x89PNG".to_vec()]).unwrap_err();
        assert!(err.to_string().contains("IHDR"), "{err}");
    }

    #[test]
    fn mac_canvas_matches_the_retired_script() {
        let got = mac_svg(Path::new("/r/assets/app-icon/pdfcraft.svg"));
        assert_eq!(
            got,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" viewBox=\"0 0 1024 1024\">\n\
             <image x=\"100\" y=\"100\" width=\"824\" height=\"824\" xlink:href=\"/r/assets/app-icon/pdfcraft.svg\"/>\n\
             </svg>\n"
        );
    }

    #[test]
    fn a_name_missing_from_path_is_not_found() {
        assert!(!on_path("pdfcraft-no-such-tool-7f3a"));
    }

    #[test]
    fn run_rejects_unexpected_arguments() {
        let err = run(&["--unexpected".into()]).unwrap_err();
        assert!(err.to_string().contains("unexpected argument"), "{err:#}");
        assert!(on_path("resvg") || run(&[]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn run_with_generates_all_icon_outputs_and_handles_tool_errors() {
        use std::os::unix::fs::PermissionsExt;

        let dir = PrivateDir::new("icons-run").expect("temp dir");
        let script = |name: &str, body: &str| {
            let path = dir.path().join(name);
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write script");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
            path
        };

        let out_dir = dir.path().join("app-icon");
        fs::create_dir_all(&out_dir).expect("create app-icon");
        fs::write(out_dir.join("pdfcraft.svg"), "<svg/>").expect("write master svg");
        fs::write(out_dir.join("pdfcraft-document.svg"), "<svg/>").expect("write doc svg");
        fs::write(dir.path().join("stub.png"), png(16, 16, 4)).expect("write stub png");

        let ok_resvg = script("resvg", r#"cp "$(dirname "$0")/stub.png" "$6""#);
        let fail_resvg = script("resvg-fail", "exit 1");
        let ok_iconutil = script("iconutil", r#"printf 'icns' > "$4""#);
        let fail_iconutil = script("iconutil-fail", "exit 1");

        assert!(run_with(&out_dir, None, None).expect_err("missing resvg").to_string().contains("resvg not found"));
        run_with(&out_dir, Some(&ok_resvg), Some(&ok_iconutil)).expect("full icon build");
        assert!(out_dir.join("pdfcraft-1024.png").is_file());
        assert!(out_dir.join("pdfcraft.ico").is_file());
        assert!(out_dir.join("pdfcraft-document.ico").is_file());
        assert!(out_dir.join("pdfcraft.icns").is_file());
        assert!(out_dir.join(format!("hicolor/scalable/apps/{ID}.svg")).is_file());

        run_with(&out_dir, Some(&ok_resvg), None).expect("without iconutil");
        let err = run_with(&out_dir, Some(&ok_resvg), Some(&fail_iconutil)).expect_err("iconutil failure");
        assert!(err.to_string().contains("iconutil failed"), "{err:#}");
        let err = render(&fail_resvg, &out_dir.join("pdfcraft.svg"), 16, &dir.path().join("bad.png")).expect_err("resvg failure");
        assert!(err.to_string().contains("resvg failed"), "{err:#}");
    }
}

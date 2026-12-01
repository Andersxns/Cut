//! Builds Cut Browser for Linux (x86-64) from Mozilla's tarball, streaming it
//! so file modes and symlinks survive being built on any system:
//!   dist/cut-browser_<version>_amd64.deb              Debian, Ubuntu, Mint, Pop!_OS…
//!   dist/cut-browser-<version>-linux-x86_64.tar.xz    any distribution (install.sh)

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use md5::{Digest, Md5};

use crate::binaries::patch_app_data;
use crate::icons::{self, ORANGE};
use crate::omni::patch_browser_omni;
use crate::product::{IDENTITY, LINUX_NAME as NAME, VERSION, app_ini, build_stamp};
use crate::sources::Versions;
use crate::tor::tor_files;

const APP: &str = "/opt/cut-browser";

/// Files from Mozilla's tarball that Cut Browser doesn't ship.
const DROP: &[&str] = &[
    "updater",
    "updater.ini",
    "update-settings.ini",
    "precomplete",
    "removed-files",
    "crashreporter",
    "crashreporter.ini",
    "crashhelper",
    "minidump-analyzer",
    "pingsender",
    "distribution/distribution.ini",
    "firefox.sig",
    "firefox-bin.sig",
    "icons/updater.png",
];

const HICOLOR: [usize; 9] = [16, 22, 24, 32, 48, 64, 128, 256, 512];

fn desktop_file(exec: &str) -> String {
    format!(
        "[Desktop Entry]
Version=1.0
Type=Application
Name=Cut Browser
GenericName=Web Browser
Comment=Browse the web privately, with Cut Search built in
Exec={exec} %u
Icon={NAME}
Terminal=false
StartupNotify=true
StartupWMClass={}
Categories=Network;WebBrowser;
Keywords=web;browser;internet;private;search;cut;
MimeType=text/html;text/xml;application/xhtml+xml;application/xml;application/pdf;image/svg+xml;image/webp;x-scheme-handler/http;x-scheme-handler/https;
Actions=new-window;new-private-window;

[Desktop Action new-window]
Name=New Window
Exec={exec} --new-window %u

[Desktop Action new-private-window]
Name=New Private Window
Exec={exec} --private-window %u
",
        IDENTITY.remoting_name
    )
}

fn sizes() -> String {
    HICOLOR.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(" ")
}

fn install_sh() -> String {
    format!(
        r#"#!/bin/sh
# Installs Cut Browser from this folder.
#   ./install.sh            for you only (~/.local), no root needed
#   sudo ./install.sh --system   for everyone (/opt/{NAME})
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
if [ "${{1:-}}" = "--system" ]; then
  dest="/opt/{NAME}"; bin="/usr/local/bin"; share="/usr/local/share"
else
  dest="${{XDG_DATA_HOME:-$HOME/.local/share}}/{NAME}"; bin="$HOME/.local/bin"; share="${{XDG_DATA_HOME:-$HOME/.local/share}}"
fi
echo "Installing Cut Browser to $dest"
rm -rf "$dest.new"
mkdir -p "$dest.new" "$bin" "$share/applications"
cp -a "$here/." "$dest.new/"
rm -f "$dest.new/install.sh"
rm -rf "$dest"
mv "$dest.new" "$dest"
ln -sf "$dest/{NAME}" "$bin/{NAME}"
for size in {sizes}; do
  mkdir -p "$share/icons/hicolor/${{size}}x${{size}}/apps"
  cp "$dest/icons/{NAME}-${{size}}.png" "$share/icons/hicolor/${{size}}x${{size}}/apps/{NAME}.png"
done
sed "s|{APP}/{NAME}|$dest/{NAME}|g" "$dest/icons/{NAME}.desktop" > "$share/applications/{NAME}.desktop"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$share/applications" >/dev/null 2>&1 || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$share/icons/hicolor" >/dev/null 2>&1 || true
echo "Done. Start Cut Browser from your applications menu, or run: {NAME}"
case ":$PATH:" in *":$bin:"*) ;; *) echo "(Add $bin to your PATH to run {NAME} from a terminal.)";; esac
"#,
        sizes = sizes()
    )
}

fn uninstall_sh() -> String {
    format!(
        r#"#!/bin/sh
# Removes Cut Browser installed with install.sh. Your profile (~/.cut) is kept;
# pass --remove-data to delete it too.
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
case "$here" in
  /opt/*) bin="/usr/local/bin"; share="/usr/local/share" ;;
  *) bin="$HOME/.local/bin"; share="${{XDG_DATA_HOME:-$HOME/.local/share}}" ;;
esac
rm -f "$bin/{NAME}" "$share/applications/{NAME}.desktop"
for size in {sizes}; do rm -f "$share/icons/hicolor/${{size}}x${{size}}/apps/{NAME}.png"; done
if [ "${{1:-}}" = "--remove-data" ]; then rm -rf "$HOME/.cut" "${{XDG_CONFIG_HOME:-$HOME/.config}}/cut" "$HOME/.cache/cut"; fi
rm -rf "$here"
echo "Cut Browser was removed."
"#,
        sizes = sizes()
    )
}

fn postinst() -> String {
    format!(
        "#!/bin/sh
set -e
if [ \"$1\" = \"configure\" ]; then
  update-alternatives --install /usr/bin/x-www-browser x-www-browser /usr/bin/{NAME} 40
  update-alternatives --install /usr/bin/gnome-www-browser gnome-www-browser /usr/bin/{NAME} 40
fi
exit 0
"
    )
}

fn prerm() -> String {
    format!(
        "#!/bin/sh
set -e
if [ \"$1\" = \"remove\" ] || [ \"$1\" = \"deconfigure\" ]; then
  update-alternatives --remove x-www-browser /usr/bin/{NAME} || true
  update-alternatives --remove gnome-www-browser /usr/bin/{NAME} || true
fi
exit 0
"
    )
}

fn copyright(v: &Versions) -> String {
    format!(
        "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: Cut Browser

Files: *
Copyright: Mozilla contributors; Cut
License: MPL-2.0
Comment: Cut Browser is built on Mozilla Firefox {}. Firefox is a
 trademark of the Mozilla Foundation; Cut Browser is not affiliated with
 Mozilla. Firefox's source code: https://github.com/mozilla-firefox/firefox

Files: opt/{NAME}/cut-search/*
Copyright: Cut
License: MIT

Files: opt/{NAME}/tor/*
Copyright: The Tor Project, Inc. and others
License: BSD-3-Clause and others (see opt/{NAME}/tor/licenses/)
Comment: Tor and its pluggable transports, from the Tor expert bundle of Tor
 Browser {}.
",
        v.firefox, v.tor
    )
}

/// One item of the app folder, in tar order.
enum Item {
    Dir(String),
    File { rel: String, mode: u32, data: Vec<u8> },
    Symlink { rel: String, target: String },
}

fn add_dirs(items: &mut Vec<Item>, dirs: &mut HashSet<String>, rel: &str) {
    let parts: Vec<&str> = rel.split('/').collect();
    for i in 1..parts.len() {
        let dir = parts[..i].join("/");
        if dirs.insert(dir.clone()) {
            items.push(Item::Dir(dir));
        }
    }
}

fn open_tar_xz(file: &Path) -> Result<tar::Archive<liblzma::read::XzDecoder<File>>> {
    Ok(tar::Archive::new(liblzma::read::XzDecoder::new_multi_decoder(File::open(file)?)))
}

/// Collects every file of the app folder.
fn assemble_app(firefox_tarball: &Path, tor_bundle: &Path, cut_search: &Path, app_dir: &Path, work: &Path, build_id: &str) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    let mut dirs = HashSet::new();
    let mut version = None;
    let default_icon = regex::Regex::new(r"^browser/chrome/icons/default/default(\d+)\.png$").unwrap();
    let mut archive = open_tar_xz(firefox_tarball)?;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let name = entry.path()?.to_string_lossy().replace('\\', "/");
        let name = name.strip_prefix("./").unwrap_or(&name);
        let name = name.strip_prefix("firefox").map(|r| r.strip_prefix('/').unwrap_or(r)).unwrap_or(name);
        let mut rel = name.trim_end_matches('/').to_string();
        if rel.is_empty() || DROP.contains(&rel.as_str()) {
            continue;
        }
        // firefox is a tiny launcher that runs "<its own name>-bin", so
        // renaming the pair keeps them working together.
        let mut parts: Vec<String> = rel.split('/').map(str::to_string).collect();
        parts[0] = match parts[0].as_str() {
            "firefox" => NAME.to_string(),
            "firefox-bin" => format!("{NAME}-bin"),
            other => other.to_string(),
        };
        rel = parts.join("/");
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            if dirs.insert(rel.clone()) {
                items.push(Item::Dir(rel));
            }
            continue;
        }
        if kind.is_symlink() {
            let target = entry.link_name()?.map(|t| t.to_string_lossy().into_owned()).unwrap_or_default();
            items.push(Item::Symlink { rel, target });
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        let mode = entry.header().mode().unwrap_or(0o644) & 0o7777;
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        if rel == format!("{NAME}-bin") {
            version = Some(patch_app_data(&mut data, &IDENTITY, build_id)?.version);
        } else if rel == "application.ini" {
            data = app_ini(&String::from_utf8_lossy(&data), build_id).into_bytes();
        } else if rel == "browser/omni.ja" {
            let tmp = work.join("omni.ja");
            fs::write(&tmp, &data)?;
            patch_browser_omni(&tmp, app_dir)?;
            data = fs::read(&tmp)?;
            fs::remove_file(&tmp)?;
        } else if let Some(m) = default_icon.captures(&rel) {
            data = icons::app_png(m[1].parse()?, ORANGE);
        }
        items.push(Item::File { rel, mode: if mode == 0 { 0o644 } else { mode }, data });
    }
    if version.is_none() {
        bail!("Mozilla's tarball didn't contain firefox-bin");
    }
    add_dirs(&mut items, &mut dirs, "distribution/policies.json");
    items.push(Item::File { rel: "distribution/policies.json".into(), mode: 0o644, data: fs::read(app_dir.join("policies.json"))? });

    // Cut Search: one program, with its pages built in.
    add_dirs(&mut items, &mut dirs, "cut-search/cut-search");
    items.push(Item::File { rel: "cut-search/cut-search".into(), mode: 0o755, data: fs::read(cut_search)? });

    // Tor, for Tor windows.
    for file in tor_files(tor_bundle)? {
        let rel = format!("tor/{}", file.rel);
        add_dirs(&mut items, &mut dirs, &rel);
        items.push(Item::File { rel, mode: file.mode, data: file.data });
    }

    // Desktop integration files, used by the .deb and by install.sh.
    add_dirs(&mut items, &mut dirs, "icons/x");
    for size in HICOLOR {
        items.push(Item::File { rel: format!("icons/{NAME}-{size}.png"), mode: 0o644, data: icons::app_png(size, ORANGE) });
    }
    items.push(Item::File { rel: format!("icons/{NAME}.svg"), mode: 0o644, data: icons::mark_svg(ORANGE).into_bytes() });
    items.push(Item::File { rel: format!("icons/{NAME}.desktop"), mode: 0o644, data: desktop_file(&format!("{APP}/{NAME}")).into_bytes() });
    Ok(items)
}

/// Every entry is owned by root and dated 2026-01-01, so packages are reproducible.
const MTIME: u64 = 1_767_225_600;

struct TarOut<W: Write> {
    tar: tar::Builder<W>,
}

impl<W: Write> TarOut<W> {
    fn new(out: W) -> Self {
        let mut tar = tar::Builder::new(out);
        tar.mode(tar::HeaderMode::Deterministic);
        TarOut { tar }
    }

    fn header(kind: tar::EntryType, mode: u32, size: u64) -> tar::Header {
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(kind);
        h.set_mode(mode);
        h.set_size(size);
        h.set_mtime(MTIME);
        h.set_uid(0);
        h.set_gid(0);
        let _ = h.set_username("root");
        let _ = h.set_groupname("root");
        h
    }

    fn dir(&mut self, name: &str) -> Result<()> {
        let mut h = Self::header(tar::EntryType::Directory, 0o755, 0);
        self.tar.append_data(&mut h, format!("{}/", name.trim_end_matches('/')), std::io::empty())?;
        Ok(())
    }

    fn file(&mut self, name: &str, data: &[u8], mode: u32) -> Result<()> {
        let mut h = Self::header(tar::EntryType::Regular, mode, data.len() as u64);
        self.tar.append_data(&mut h, name, data)?;
        Ok(())
    }

    fn symlink(&mut self, name: &str, target: &str) -> Result<()> {
        let mut h = Self::header(tar::EntryType::Symlink, 0o777, 0);
        self.tar.append_link(&mut h, name, target)?;
        Ok(())
    }

    fn finish(self) -> Result<W> {
        Ok(self.tar.into_inner()?)
    }
}

fn xz_writer(file: &Path) -> Result<liblzma::write::XzEncoder<BufWriter<File>>> {
    let threads = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1);
    let stream = liblzma::stream::MtStreamBuilder::new().preset(6).threads(threads).check(liblzma::stream::Check::Crc64).encoder()?;
    Ok(liblzma::write::XzEncoder::new_stream(BufWriter::new(File::create(file)?), stream))
}

fn finish_xz(encoder: liblzma::write::XzEncoder<BufWriter<File>>) -> Result<()> {
    encoder.finish()?.flush()?;
    Ok(())
}

/// ar(1) archive member, the container format of .deb files.
fn ar_member(out: &mut impl Write, name: &str, data: &[u8]) -> Result<()> {
    let header = format!("{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", "0", "0", "0", "100644", data.len());
    out.write_all(header.as_bytes())?;
    out.write_all(data)?;
    if data.len() % 2 == 1 {
        out.write_all(b"\n")?;
    }
    Ok(())
}

pub fn build_linux(
    firefox_tarball: &Path,
    tor_bundle: &Path,
    cut_search: &Path,
    work: &Path,
    app_dir: &Path,
    dist: &Path,
    versions: &Versions,
) -> Result<Vec<PathBuf>> {
    let _ = fs::remove_dir_all(work);
    fs::create_dir_all(work)?;
    let build_id = build_stamp();
    let items = assemble_app(firefox_tarball, tor_bundle, cut_search, app_dir, work, &build_id)?;
    let mut outputs = Vec::new();

    // 1. Portable archive with install.sh.
    let tarball = dist.join(format!("{NAME}-{VERSION}-linux-x86_64.tar.xz"));
    let mut tar = TarOut::new(xz_writer(&tarball)?);
    tar.dir(NAME)?;
    for item in &items {
        match item {
            Item::Dir(rel) => tar.dir(&format!("{NAME}/{rel}"))?,
            Item::Symlink { rel, target } => tar.symlink(&format!("{NAME}/{rel}"), target)?,
            Item::File { rel, mode, data } => tar.file(&format!("{NAME}/{rel}"), data, *mode)?,
        }
    }
    tar.file(&format!("{NAME}/install.sh"), install_sh().as_bytes(), 0o755)?;
    tar.file(&format!("{NAME}/uninstall.sh"), uninstall_sh().as_bytes(), 0o755)?;
    finish_xz(tar.finish()?)?;
    outputs.push(tarball);

    // 2. Debian package.
    let mut md5sums = Vec::new();
    let mut installed_bytes = 0usize;
    let data_path = work.join("data.tar.xz");
    let mut tar = TarOut::new(xz_writer(&data_path)?);
    let mut dirs: Vec<String> = [
        "./opt",
        &format!(".{APP}"),
        "./usr",
        "./usr/bin",
        "./usr/share",
        "./usr/share/applications",
        "./usr/share/icons",
        "./usr/share/icons/hicolor",
        "./usr/share/doc",
        &format!("./usr/share/doc/{NAME}"),
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    for size in HICOLOR {
        dirs.push(format!("./usr/share/icons/hicolor/{size}x{size}"));
        dirs.push(format!("./usr/share/icons/hicolor/{size}x{size}/apps"));
    }
    dirs.push("./usr/share/icons/hicolor/scalable".into());
    dirs.push("./usr/share/icons/hicolor/scalable/apps".into());
    tar.dir(".")?;
    for d in &dirs {
        tar.dir(d)?;
    }
    let mut add = |tar: &mut TarOut<_>, name: &str, content: &[u8], mode: u32| -> Result<()> {
        tar.file(name, content, mode)?;
        md5sums.push(format!("{}  {}", hex::encode(Md5::digest(content)), &name[2..]));
        installed_bytes += content.len();
        Ok(())
    };
    for item in &items {
        match item {
            Item::Dir(rel) => tar.dir(&format!(".{APP}/{rel}"))?,
            Item::Symlink { rel, target } => tar.symlink(&format!(".{APP}/{rel}"), target)?,
            Item::File { rel, mode, data } => add(&mut tar, &format!(".{APP}/{rel}"), data, *mode)?,
        }
    }
    tar.symlink(&format!("./usr/bin/{NAME}"), &format!("{APP}/{NAME}"))?;
    add(&mut tar, &format!("./usr/share/applications/{NAME}.desktop"), desktop_file(&format!("/usr/bin/{NAME}")).as_bytes(), 0o644)?;
    for size in HICOLOR {
        add(&mut tar, &format!("./usr/share/icons/hicolor/{size}x{size}/apps/{NAME}.png"), &icons::app_png(size, ORANGE), 0o644)?;
    }
    add(&mut tar, &format!("./usr/share/icons/hicolor/scalable/apps/{NAME}.svg"), icons::mark_svg(ORANGE).as_bytes(), 0o644)?;
    add(&mut tar, &format!("./usr/share/doc/{NAME}/copyright"), copyright(versions).as_bytes(), 0o644)?;
    finish_xz(tar.finish()?)?;

    let deb_version = format!("{VERSION}+firefox{}", versions.firefox);
    let control = format!(
        "Package: {NAME}
Version: {deb_version}
Architecture: amd64
Maintainer: Cut Browser <cut-browser@localhost>
Installed-Size: {}
Depends: libgtk-3-0t64 | libgtk-3-0, libasound2t64 | libasound2, libx11-xcb1, libdbus-1-3, libc6 (>= 2.28)
Provides: www-browser, gnome-www-browser
Section: web
Priority: optional
Description: Private web browser with Cut Search built in
 Cut Browser is a privacy-focused web browser built on Mozilla Firefox
 {}. It sends no telemetry, blocks trackers and ads, and
 searches with Cut Search, a metasearch engine that runs on your own
 computer and asks search engines for you, without cookies or tracking.
",
        installed_bytes.div_ceil(1024),
        versions.firefox
    );
    let control_path = work.join("control.tar.xz");
    let mut tar = TarOut::new(xz_writer(&control_path)?);
    tar.dir(".")?;
    tar.file("./control", control.as_bytes(), 0o644)?;
    tar.file("./md5sums", format!("{}\n", md5sums.join("\n")).as_bytes(), 0o644)?;
    tar.file("./postinst", postinst().as_bytes(), 0o755)?;
    tar.file("./prerm", prerm().as_bytes(), 0o755)?;
    finish_xz(tar.finish()?)?;

    let deb = dist.join(format!("{NAME}_{deb_version}_amd64.deb"));
    let mut out = BufWriter::new(File::create(&deb)?);
    out.write_all(b"!<arch>\n")?;
    ar_member(&mut out, "debian-binary", b"2.0\n")?;
    ar_member(&mut out, "control.tar.xz", &fs::read(&control_path)?)?;
    ar_member(&mut out, "data.tar.xz", &fs::read(&data_path)?)?;
    out.flush()?;
    outputs.push(deb);
    let _ = fs::remove_dir_all(work);
    Ok(outputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ar_headers_are_sixty_bytes() {
        let mut out = Vec::new();
        ar_member(&mut out, "debian-binary", b"2.0\n").unwrap();
        assert_eq!(&out[..60].len(), &60);
        assert_eq!(&out[58..60], b"`\n");
        assert_eq!(&out[60..], b"2.0\n");
    }
}

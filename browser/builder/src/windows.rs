//! Builds the Windows app folder ("Cut Browser") from Mozilla's installer,
//! and the installer that carries it.

use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::binaries::{patch_app_data, rebrand_executable};
use crate::icons::{self, ORANGE, PURPLE};
use crate::omni::patch_browser_omni;
use crate::product::{DESCRIPTION, IDENTITY, NAME, VENDOR, VERSION, app_ini, build_stamp};
use crate::tor::tor_files;
use crate::zip::zip_directory;

/// Firefox pieces Cut Browser doesn't ship: Mozilla's updater and
/// maintenance service, telemetry senders, the crash reporter, Mozilla's
/// installer helpers and extra launchers.
const REMOVE: &[&str] = &[
    "updater.exe",
    "updater.ini",
    "update-settings.ini",
    "maintenanceservice.exe",
    "maintenanceservice_installer.exe",
    "precomplete",
    "removed-files",
    "pingsender.exe",
    "default-browser-agent.exe",
    "crashreporter.exe",
    "crashhelper.exe",
    "minidump-analyzer.exe",
    "uninstall",
    "private_browsing.exe",
    "private_browsing.VisualElementsManifest.xml",
    "browser/VisualElements/PrivateBrowsing_150.png",
    "browser/VisualElements/PrivateBrowsing_70.png",
    "desktop-launcher",
    "nmhproxy.exe",
    "firefox.exe.sig",
];

fn remove_any(path: &Path) {
    if path.is_dir() {
        let _ = fs::remove_dir_all(path);
    } else {
        let _ = fs::remove_file(path);
    }
}

/// Mozilla's installer is a 7-Zip archive; Windows' tar reads it directly,
/// so nothing of Mozilla's installer ever runs.
pub fn extract_firefox(installer: &Path, work: &Path) -> Result<PathBuf> {
    let _ = fs::remove_dir_all(work);
    fs::create_dir_all(work)?;
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let tar = Path::new(&system_root).join("System32").join("tar.exe");
    let status =
        Command::new(&tar).arg("-xf").arg(installer).arg("-C").arg(work).arg("core").status().with_context(|| format!("couldn't run {}", tar.display()))?;
    if !status.success() {
        bail!("tar couldn't unpack {}", installer.display());
    }
    Ok(work.join("core"))
}

/// The icons for firefox.exe's icon groups, drawn once.
struct ExeIcons {
    app: Vec<u8>,
    document: Vec<u8>,
    private: Vec<u8>,
    pdf: Vec<u8>,
}

impl ExeIcons {
    fn draw() -> Self {
        ExeIcons { app: icons::app_ico(ORANGE), document: icons::document_ico(), private: icons::app_ico(PURPLE), pdf: icons::pdf_ico() }
    }

    /// Icon groups in firefox.exe: 1 app, 2 document, 3/4 jump-list glyphs
    /// (kept), 5 private window, 6 PDF, 1100+ alternative app icons, 32512 default.
    fn for_group(&self, group: u32) -> Option<Vec<u8>> {
        match group {
            3 | 4 => None,
            2 => Some(self.document.clone()),
            5 => Some(self.private.clone()),
            6 => Some(self.pdf.clone()),
            _ => Some(self.app.clone()),
        }
    }
}

pub struct Staged {
    pub stage: PathBuf,
    pub version: String,
}

pub fn stage_windows(firefox_installer: &Path, tor_bundle: &Path, cut_search: &Path, work: &Path, app_dir: &Path) -> Result<Staged> {
    let core = extract_firefox(firefox_installer, work)?;
    let stage = work.join(NAME);
    fs::rename(&core, &stage)?;
    for rel in REMOVE {
        remove_any(&stage.join(rel));
    }

    // The executable: Cut's identity, icons and version details.
    let mut exe = fs::read(stage.join("firefox.exe"))?;
    let info = patch_app_data(&mut exe, &IDENTITY, &build_stamp())?;
    let exe_icons = ExeIcons::draw();
    let strings: Vec<(&str, String)> = vec![
        ("ProductName", NAME.into()),
        ("FileDescription", NAME.into()),
        ("CompanyName", VENDOR.into()),
        ("InternalName", "cut".into()),
        ("OriginalFilename", "cut.exe".into()),
        ("LegalCopyright", "Cut Browser is built on Mozilla Firefox, available under the MPL 2.0.".into()),
        ("LegalTrademarks", "Firefox is a trademark of the Mozilla Foundation. Cut Browser is not affiliated with Mozilla.".into()),
        ("Comments", DESCRIPTION.into()),
        ("FileVersion", info.version.clone()),
        ("ProductVersion", info.version.clone()),
    ];
    let rebranded = rebrand_executable(&exe, |group| exe_icons.for_group(group), &strings)?;
    fs::write(stage.join("cut.exe"), rebranded)?;
    fs::remove_file(stage.join("firefox.exe"))?;
    fs::write(stage.join("cut.ico"), &exe_icons.app)?;

    let original_ini = fs::read_to_string(stage.join("application.ini"))?;
    fs::write(stage.join("application.ini"), app_ini(&original_ini, &info.build_id))?;

    // Start-menu tiles.
    remove_any(&stage.join("firefox.VisualElementsManifest.xml"));
    fs::write(
        stage.join("cut.VisualElementsManifest.xml"),
        "<Application xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance'>
  <VisualElements
      ShowNameOnSquare150x150Logo='on'
      Square150x150Logo='browser\\VisualElements\\VisualElements_150.png'
      Square70x70Logo='browser\\VisualElements\\VisualElements_70.png'
      ForegroundText='light'
      BackgroundColor='#17161c'/>
</Application>
",
    )?;
    let visual = stage.join("browser").join("VisualElements");
    fs::write(visual.join("VisualElements_150.png"), icons::centred_png(300, 300, 150.0))?;
    fs::write(visual.join("VisualElements_70.png"), icons::centred_png(142, 142, 84.0))?;

    // The interface, branding and default prefs. A pristine copy of
    // Mozilla's archive is kept so the interface can be re-applied quickly.
    let omni = stage.join("browser").join("omni.ja");
    fs::copy(&omni, work.join("browser-omni.orig.ja"))?;
    patch_browser_omni(&omni, app_dir)?;

    fs::create_dir_all(stage.join("distribution"))?;
    fs::copy(app_dir.join("policies.json"), stage.join("distribution").join("policies.json"))?;

    stage_cut_search(&stage, cut_search)?;
    for file in tor_files(tor_bundle)? {
        let dest = stage.join("tor").join(&file.rel);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::write(dest, file.data)?;
    }
    Ok(Staged { stage, version: info.version })
}

/// Cut Search is a single program, with its pages and styles built in.
fn stage_cut_search(stage: &Path, cut_search: &Path) -> Result<()> {
    let dir = stage.join("cut-search");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    fs::copy(cut_search, dir.join("cut-search.exe")).with_context(|| format!("couldn't copy {}", cut_search.display()))?;
    Ok(())
}

/// Re-applies the interface (from the pristine archive) and Cut Search to a
/// staged build; used while developing.
pub fn reapply_interface(work: &Path, app_dir: &Path, cut_search: &Path) -> Result<PathBuf> {
    let stage = work.join(NAME);
    let omni = stage.join("browser").join("omni.ja");
    // A browser that has just exited can hold its files for a moment.
    for attempt in 1.. {
        match fs::copy(work.join("browser-omni.orig.ja"), &omni) {
            Ok(_) => break,
            Err(e) if attempt < 20 => {
                let _ = e;
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            Err(e) => bail!("{} is in use; is Cut Browser still running? ({e})", omni.display()),
        }
    }
    patch_browser_omni(&omni, app_dir)?;
    fs::copy(app_dir.join("policies.json"), stage.join("distribution").join("policies.json"))?;
    stage_cut_search(&stage, cut_search)?;
    Ok(stage)
}

/// The installer is cut-setup.exe with the browser appended as a zip, and a
/// trailer giving the zip's size. The uninstaller is cut-setup.exe as it
/// is: without a payload, it uninstalls.
pub const PAYLOAD_MAGIC: &[u8; 8] = b"CUTSETUP";

/// Gives the installer Cut's icon and its manifest (no elevation, sharp on
/// high-DPI screens, long paths).
fn brand_setup(setup: &[u8], manifest: &str) -> Result<Vec<u8>> {
    let mut image = editpe::Image::parse(setup.to_vec()).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let mut resources = image.resource_directory().cloned().unwrap_or_default();
    resources.set_main_icon(icons::app_ico(ORANGE)).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    resources.set_manifest(manifest).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    image.set_resource_directory(resources).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    Ok(image.data().to_vec())
}

pub fn build_windows_installer(stage: &Path, setup: &Path, manifest: &Path, work: &Path, dist: &Path) -> Result<PathBuf> {
    let branded = work.join("cut-setup.exe");
    fs::write(&branded, brand_setup(&fs::read(setup)?, &fs::read_to_string(manifest)?)?)?;
    let setup = branded.as_path();
    fs::copy(setup, stage.join("uninstall.exe"))?;
    let payload = work.join("payload.zip");
    let count = zip_directory(stage, BufWriter::new(fs::File::create(&payload)?), 9)?;
    let size = fs::metadata(&payload)?.len();
    println!("  payload: {count} files, {:.1} MB", size as f64 / 1048576.0);
    let out = dist.join(format!("Cut-Browser-{VERSION}-Setup-x64.exe"));
    let mut file = BufWriter::new(fs::File::create(&out)?);
    file.write_all(&fs::read(setup)?)?;
    std::io::copy(&mut fs::File::open(&payload)?, &mut file)?;
    file.write_all(&size.to_le_bytes())?;
    file.write_all(PAYLOAD_MAGIC)?;
    file.flush()?;
    fs::remove_file(&payload)?;
    fs::remove_file(setup)?;
    Ok(out)
}

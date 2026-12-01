//! Applies Cut Browser to Firefox's browser/omni.ja: branding, default
//! prefs, and the chrome files that make up Cut's interface.

use std::path::Path;

use anyhow::{Context, Result, bail};
use regex::Regex;

use crate::icons::{self, ORANGE, PURPLE};
use crate::product::VERSION;
use crate::zip::{Entry, find, read_zip, write_zip};

const CUT_CHROME: &str = "chrome/browser/content/browser/cut/";

// ---------- Branding ----------
//
// Everything in browser/omni.ja that names or pictures Firefox, replaced
// with Cut Browser's own. Mozilla's trademark policy asks that modified
// builds not use Firefox's name or logo; "based on Firefox" is fine.

const MPL_HASH: &str = "# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at http://mozilla.org/MPL/2.0/.
";

const MPL_BLOCK: &str = "/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */
";

const BRAND_FTL: &str = "
-brand-shorter-name = Cut
-brand-short-name = Cut Browser
-brand-shortcut-name = Cut Browser
-brand-full-name = Cut Browser
-brand-product-name = Cut Browser
-vendor-short-name = Cut
trademarkInfo = Cut Browser is built on Mozilla Firefox. Firefox is a trademark of the Mozilla Foundation; Cut Browser is not affiliated with or endorsed by Mozilla.
";

const BRAND_PROPERTIES: &str = "
brandShorterName=Cut
brandShortName=Cut Browser
brandFullName=Cut Browser
vendorShortName=Cut
";

/// Replaces firefox-branding.js: no Mozilla update, release-notes or welcome pages.
const BRANDING_PREFS: &str = r#"
pref("startup.homepage_override_url", "");
pref("startup.homepage_welcome_url", "");
pref("startup.homepage_welcome_url.additional", "");
pref("app.update.interval", 86400);
pref("app.update.promptWaitTime", 691200);
pref("app.update.url.manual", "");
pref("app.update.url.details", "");
pref("app.releaseNotesURL", "");
pref("app.releaseNotesURL.aboutDialog", "");
pref("app.releaseNotesURL.prompt", "");
pref("app.update.checkInstallTime.days", 63);
pref("app.update.badgeWaitTime", 345600);
pref("devtools.selfxss.count", 0);
"#;

const ABOUT_DIALOG_CSS: &str = r#"
#aboutDialogContainer {
  background-color: #17161c;
  color: #f4f3f6;
  color-scheme: dark;
}

#bottomBox {
  background-color: #111015;
}

#trademark {
  color: #8f8d98;
}

#rightBox {
  background-image: url("chrome://branding/content/about-wordmark.svg");
  background-repeat: no-repeat;
  background-size: auto 44px;
  -moz-context-properties: fill;
  fill: #f4f3f6;
  margin-inline: 30px;
  padding-top: 76px;
}

#bottomBox {
  padding: 15px 10px;
}

#trademark {
  font-size: xx-small;
  text-align: center;
  margin-block: 10px;
}

/* Mozilla's help, feedback, donation, release-note, terms and privacy links
 * are about Firefox and Mozilla's services, not Cut Browser. */
#releasenotes,
#aboutDialogHelpLink,
#submit-feedback,
#contributeDesc,
#contributeDescReferrals,
#currentChannelText,
[data-l10n-id="bottom-links-terms"],
[data-l10n-id="bottom-links-privacy"] {
  display: none !important;
}

#updateIcon {
  display: none;
}
"#;

/// A PDF page in the 256-unit box of Firefox's document_pdf.svg.
const PDF_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 256 256">
  <path d="M58 14h96l58 58v156a14 14 0 0 1-14 14H58a14 14 0 0 1-14-14V28a14 14 0 0 1 14-14z" fill="#fff" stroke="#c9c9d1" stroke-width="4"/>
  <path d="M154 14v58h58z" fill="#dcdce2"/>
  <g transform="translate(92 58) scale(1.5)" fill="#e0552b" stroke="#e0552b" stroke-width="6.4" stroke-linejoin="round">
    <path d="M34.238 6.836A17.8 17.8 0 0 0 10.036 31.038Z"/>
    <path d="M39.564 15.362A17.8 17.8 0 0 1 15.362 39.564Z"/>
  </g>
  <rect x="44" y="150" width="168" height="76" rx="6" fill="#d92d20"/>
  <text x="128" y="211" text-anchor="middle" fill="#fff" font-family="'Segoe UI', Arial, sans-serif" font-size="54" font-weight="700">PDF</text>
</svg>
"##;

pub fn branding_files() -> Vec<(String, Vec<u8>)> {
    let b = "chrome/browser/content/branding/";
    let mut files: Vec<(String, Vec<u8>)> = vec![
        ("localization/en-US/branding/brand.ftl".into(), format!("{MPL_HASH}{BRAND_FTL}").into_bytes()),
        ("chrome/en-US/locale/branding/brand.properties".into(), format!("{MPL_HASH}{BRAND_PROPERTIES}").into_bytes()),
        ("defaults/preferences/firefox-branding.js".into(), format!("{MPL_BLOCK}{BRANDING_PREFS}").into_bytes()),
        (format!("{b}aboutDialog.css"), format!("{MPL_BLOCK}{ABOUT_DIALOG_CSS}").into_bytes()),
        (format!("{b}about-logo.svg"), icons::mark_svg(ORANGE).into_bytes()),
        (format!("{b}about-wordmark.svg"), icons::wordmark_svg("context-fill").into_bytes()),
        (format!("{b}firefox-wordmark.svg"), icons::wordmark_svg("context-fill #17161c").into_bytes()),
        (format!("{b}document_pdf.svg"), PDF_SVG.as_bytes().to_vec()),
        (format!("{b}document.ico"), icons::document_ico()),
        (format!("{b}about.png"), icons::centred_png(300, 236, 180.0)),
        (format!("{b}about-logo.png"), icons::app_png(192, ORANGE)),
        (format!("{b}about-logo@2x.png"), icons::app_png(384, ORANGE)),
        (format!("{b}about-logo-private.png"), icons::app_png(192, PURPLE)),
        (format!("{b}about-logo-private@2x.png"), icons::app_png(384, PURPLE)),
    ];
    for size in [16, 32, 48, 64, 128] {
        files.push((format!("{b}icon{size}.png"), icons::app_png(size, ORANGE)));
    }
    files
}

// ---------- Text edits ----------

/// Replaces one message (and its indented attribute lines) in a Fluent file.
fn replace_fluent(text: &str, id: &str, definition: &str, name: &str) -> Result<String> {
    let pattern = Regex::new(&format!(r"(?m)^{} =.*(?:\n[ \t]+.*)*", regex::escape(id))).unwrap();
    if !pattern.is_match(text) {
        bail!("{name}: couldn't find the \"{id}\" string");
    }
    Ok(pattern.replace(text, regex::NoExpand(definition)).into_owned())
}

/// The About dialog, told the truth: Cut Browser, built on Firefox, updated
/// by Cut Browser itself rather than by Mozilla.
fn about_dialog_strings(text: &str) -> Result<String> {
    let name = "aboutDialog.ftl";
    let mut t =
        replace_fluent(text, "aboutDialog-version", &format!("aboutDialog-version = Cut Browser {VERSION} · Firefox {{ $version }} ({{ $bits }}-bit)"), name)?;
    t = replace_fluent(
        &t,
        "aboutdialog-version-arch",
        &format!("aboutdialog-version-arch = Cut Browser {VERSION} · Firefox {{ $version }} ({{ $arch }})"),
        name,
    )?;
    t = replace_fluent(&t, "update-policy-disabled", "update-policy-disabled = Cut Browser updates itself: see Settings › Cut Browser.", name)?;
    // Settings' About page shows Cut Browser's updates (cut-prefs.js); this
    // is only seen if that ever fails.
    t = replace_fluent(
        &t,
        "settings-update-policy-disabled",
        "settings-update-policy-disabled =\n    .label = Cut Browser updates itself: see Settings › Cut Browser.",
        name,
    )?;
    replace_fluent(
        &t,
        "community-2",
        r#"community-2 = { -brand-short-name } is a private web browser with Cut Search built in. It is built on <label data-l10n-name="community-mozillaLink">Mozilla Firefox</label>, made by a <label data-l10n-name="community-creditsLink">global community</label>."#,
        name,
    )
}

/// Inserts `addition` before `marker`, failing loudly if Firefox changed the
/// file so the marker is gone (better a failed build than a silently
/// unbranded one).
fn insert_before(text: &str, marker: &str, addition: &str, name: &str) -> Result<String> {
    let at = text.find(marker).with_context(|| format!("{name}: couldn't find {marker:?}"))?;
    Ok(format!("{}{addition}{}", &text[..at], &text[at..]))
}

/// Inserts `addition` after the empty element (<tag … />) that starts with `marker`.
fn insert_after_element(text: &str, marker: &str, addition: &str, name: &str) -> Result<String> {
    let at = text.find(marker).with_context(|| format!("{name}: couldn't find {marker:?}"))?;
    let end = text[at..].find("/>").map(|e| at + e).with_context(|| format!("{name}: {marker:?} isn't an empty element"))?;
    if text[at..end].contains('>') {
        bail!("{name}: {marker:?} isn't an empty element");
    }
    Ok(format!("{}{addition}{}", &text[..end + 2], &text[end + 2..]))
}

/// Tor windows: the menu items, Alt+Shift+N, the link menu item and the
/// ".onion" button in the address bar. cut-window.js makes them work. Items
/// marked cut-tor-item are for opening Tor windows; cut-tor-only ones appear
/// only in Tor windows.
fn tor_window_markup(t: &str) -> Result<String> {
    let name = "browser.xhtml";
    let mut t = insert_before(
        t,
        "<command id=\"Tools:PrivateBrowsing\"",
        "<command id=\"Cut:NewTorWindow\"/>\n<command id=\"Cut:NewIdentity\"/>\n<command id=\"Cut:NewTorCircuit\"/>\n",
        name,
    )?;
    t = insert_before(
        &t,
        "<key id=\"key_privatebrowsing\"",
        "<key id=\"key_cutTorWindow\" key=\"N\" modifiers=\"alt,shift\" command=\"Cut:NewTorWindow\"/>\n",
        name,
    )?;
    t = insert_after_element(
        &t,
        "<toolbarbutton id=\"appMenu-new-private-window-button2\"",
        concat!(
            "\n<toolbarbutton id=\"appMenu-new-tor-window-button\" class=\"subviewbutton cut-tor-item\" label=\"New Tor window\" key=\"key_cutTorWindow\" command=\"Cut:NewTorWindow\"/>",
            "\n<toolbarbutton id=\"appMenu-cut-new-circuit\" class=\"subviewbutton cut-tor-only\" label=\"New Tor circuit for this site\" command=\"Cut:NewTorCircuit\"/>",
            "\n<toolbarbutton id=\"appMenu-cut-new-identity\" class=\"subviewbutton cut-tor-only\" label=\"New identity\" command=\"Cut:NewIdentity\"/>"
        ),
        name,
    )?;
    t = insert_after_element(
        &t,
        "<menuitem id=\"menu_newPrivateWindow\"",
        "\n<menuitem id=\"menu_newTorWindow\" class=\"cut-tor-item\" label=\"New Tor Window\" accesskey=\"r\" key=\"key_cutTorWindow\" command=\"Cut:NewTorWindow\"/>",
        name,
    )?;
    t = insert_after_element(
        &t,
        "<menuitem id=\"context-openlinkprivate\"",
        "\n<menuitem id=\"context-openlinkintor\" class=\"context-menu-open-link cut-tor-item\" label=\"Open Link in New Tor Window\" accesskey=\"r\" hidden=\"true\"/>",
        name,
    )?;
    insert_before(
        &t,
        "<hbox id=\"star-button-box\"",
        "<hbox id=\"cut-onion-button\" class=\"urlbar-page-action\" role=\"button\" hidden=\"true\"><image class=\"urlbar-icon\"/><label class=\"cut-onion-label\" value=\".onion\"/></hbox>\n",
        name,
    )
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) -> Result<()> {
    let mut items: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    items.sort_by_key(|e| e.file_name());
    for item in items {
        let name = item.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
        if item.file_type()?.is_dir() {
            walk(&item.path(), &rel, out)?;
        } else {
            out.push(rel);
        }
    }
    Ok(())
}

fn put(entries: &mut Vec<Entry>, name: &str, data: Vec<u8>) {
    match find(entries, name) {
        Some(entry) => entry.set(data),
        None => entries.push(Entry::new(name, data)),
    }
}

fn edit(entries: &mut [Entry], name: &str, f: impl FnOnce(&str) -> Result<String>) -> Result<()> {
    let entry = find(entries, name).with_context(|| format!("{name} is missing from browser/omni.ja"))?;
    let text = entry.text()?;
    entry.set(f(&text)?.into_bytes());
    Ok(())
}

pub fn patch_browser_omni(file: &Path, app_dir: &Path) -> Result<usize> {
    let mut entries = read_zip(&std::fs::read(file)?)?;

    for (name, data) in branding_files() {
        if find(&mut entries, &name).is_none() && !name.starts_with("chrome/browser/content/branding/") {
            bail!("{name} is missing from browser/omni.ja");
        }
        put(&mut entries, &name, data);
    }
    // Cut Browser's own version, which the updater compares with new
    // releases, and its release notes ("What's new" in Settings and the
    // About dialog).
    let notes = format!("https://github.com/Andersxns/Cut/releases/tag/v{VERSION}");
    let prefs = std::fs::read_to_string(app_dir.join("prefs").join("cut.js"))?;
    put(
        &mut entries,
        "defaults/preferences/cut.js",
        format!(
            "{}\n\npref(\"cut.version\", \"{VERSION}\");\npref(\"app.releaseNotesURL\", \"{notes}\");\npref(\"app.releaseNotesURL.aboutDialog\", \"{notes}\");\n",
            prefs.trim_end()
        )
        .into_bytes(),
    );

    let chrome_dir = app_dir.join("chrome");
    let mut chrome = Vec::new();
    walk(&chrome_dir, "", &mut chrome)?;
    for rel in chrome {
        put(&mut entries, &format!("{CUT_CHROME}{rel}"), std::fs::read(chrome_dir.join(&rel))?);
    }

    // resource://cut/ serves the same folder, for Cut's modules and pages.
    edit(&mut entries, "chrome/chrome.manifest", |t| Ok(format!("{}\nresource cut browser/content/browser/cut/\n", t.trim_end())))?;

    edit(&mut entries, "chrome/browser/content/browser/browser.xhtml", |t| {
        let t = insert_before(
            t,
            "</head>",
            "<link rel=\"stylesheet\" href=\"chrome://browser/content/cut/cut.css\" />\n<script src=\"chrome://browser/content/cut/cut-window.js\"></script>\n",
            "browser.xhtml",
        )?;
        tor_window_markup(&t)
    })?;

    edit(&mut entries, "localization/en-US/browser/aboutDialog.ftl", about_dialog_strings)?;

    // Settings: a "Cut Browser" pane, first in the list.
    let pane_source = std::fs::read_to_string(app_dir.join("preferences").join("pane.xhtml"))?;
    let pane = Regex::new(r"^<!--[\s\S]*?-->\s*").unwrap().replace(&pane_source, "").into_owned();
    edit(&mut entries, "chrome/browser/content/browser/preferences/preferences.xhtml", |t| {
        let name = "preferences.xhtml";
        let t = insert_before(
            t,
            "<html:moz-page-nav-button id=\"category-general\"",
            "<html:moz-page-nav-button id=\"category-cut\" view=\"paneCut\" iconsrc=\"chrome://browser/content/cut/icons/mark.svg\">Cut Browser</html:moz-page-nav-button>\n      ",
            name,
        )?;
        let t = insert_before(&t, "<html:template id=\"template-paneGeneral\">", &format!("{pane}\n"), name)?;
        insert_before(
            &t,
            "<script src=\"chrome://browser/content/preferences/extensionControlled.js\"/>",
            "<script src=\"chrome://browser/content/cut/cut-prefs.js\"/>\n",
            name,
        )
    })?;

    // Settings' About page (adapted by cut-prefs.js): Cut's mark on its
    // heading rather than Firefox's logo (cosmetic, so it's skipped if
    // Firefox moved it), and the label its update-history row takes while an
    // update waits.
    edit(&mut entries, "chrome/browser/content/browser/preferences/preferences.js", |t| {
        let re = Regex::new(r#"(about: \{\s*l10nId: "about-firefox-header",\s*iconSrc: )"chrome://browser/skin/sidebar/firefox\.svg""#).unwrap();
        Ok(re.replace(t, r#"${1}"chrome://browser/content/cut/icons/mark.svg""#).into_owned())
    })?;
    edit(&mut entries, "localization/en-US/browser/preferences/preferences.ftl", |t| {
        Ok(format!("{}\n\ncut-update-whats-new =\n    .label = What’s new in {{ -brand-short-name }} {{ $version }}\n    .accesskey = W\n", t.trim_end()))
    })?;

    write_zip(file, &mut entries, 9)?;
    Ok(entries.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_edits() {
        assert_eq!(insert_before("ab</head>", "</head>", "X", "t").unwrap(), "abX</head>");
        assert_eq!(insert_after_element("<a id=\"x\" b=\"1\"/><c/>", "<a id=\"x\"", "Y", "t").unwrap(), "<a id=\"x\" b=\"1\"/>Y<c/>");
        assert!(insert_after_element("<a id=\"x\">text</a>", "<a id=\"x\"", "Y", "t").is_err());
        let ftl = "a = 1\nb = 2\n    .label = old\nc = 3\n";
        assert_eq!(replace_fluent(ftl, "b", "b = new", "t").unwrap(), "a = 1\nb = new\nc = 3\n");
    }
}

//! Firefox compiles its identity (vendor, name, remoting name, crash and
//! update servers) into the launcher executable as a StaticXREAppData struct.
//! Cut Browser rewrites those strings in place so the browser runs as "Cut" —
//! with its own profile folder and single-instance name — without needing a
//! command-line flag that shortcuts, taskbar pins and default-browser
//! handlers could lose.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, bail};

use crate::product::Identity;

pub const FIREFOX_APP_ID: &str = "{ec8030f7-c20a-464f-9b0e-13a3a9e97384}";
const NS_XRE_ENABLE_CRASH_REPORTER: u32 = 1 << 3;

// StaticXREAppData (64-bit): 16 pointer-sized slots, flags in slot 7.
const SLOT_VENDOR: usize = 0;
const SLOT_NAME: usize = 1;
const SLOT_REMOTING: usize = 2;
const SLOT_VERSION: usize = 3;
const SLOT_BUILD_ID: usize = 4;
const SLOT_ID: usize = 5;
const SLOT_FLAGS: usize = 7;
const SLOT_CRASH_URL: usize = 10;
const SLOT_UPDATE_URL: usize = 15;

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(b[at..at + 2].try_into().unwrap())
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

#[derive(PartialEq)]
enum Kind {
    Pe,
    Elf,
}

struct Section {
    vaddr: u64,
    size: u64,
    offset: u64,
}

struct Layout {
    kind: Kind,
    sections: Vec<Section>,
}

/// Maps between file offsets and virtual addresses for PE and ELF images.
fn image_layout(buf: &[u8]) -> Result<Layout> {
    if u16_at(buf, 0) == 0x5a4d {
        let pe = u32_at(buf, 0x3c) as usize;
        let optional = pe + 24;
        if u16_at(buf, optional) != 0x20b {
            bail!("expected a 64-bit PE image");
        }
        let base = u64_at(buf, optional + 24);
        let count = u16_at(buf, pe + 6) as usize;
        let table = optional + u16_at(buf, pe + 20) as usize;
        let sections = (0..count)
            .map(|i| {
                let o = table + i * 40;
                Section { vaddr: base + u32_at(buf, o + 12) as u64, size: u32_at(buf, o + 16) as u64, offset: u32_at(buf, o + 20) as u64 }
            })
            .collect();
        return Ok(Layout { kind: Kind::Pe, sections });
    }
    if buf[0..4] == [0x7f, b'E', b'L', b'F'] {
        if buf[4] != 2 || buf[5] != 1 {
            bail!("expected a 64-bit little-endian ELF image");
        }
        let phoff = u64_at(buf, 0x20) as usize;
        let phentsize = u16_at(buf, 0x36) as usize;
        let phnum = u16_at(buf, 0x38) as usize;
        let sections = (0..phnum)
            .map(|i| phoff + i * phentsize)
            .filter(|o| u32_at(buf, *o) == 1) // PT_LOAD
            .map(|o| Section { vaddr: u64_at(buf, o + 0x10), size: u64_at(buf, o + 0x20), offset: u64_at(buf, o + 0x08) })
            .collect();
        return Ok(Layout { kind: Kind::Elf, sections });
    }
    bail!("unknown executable format")
}

impl Layout {
    fn to_vaddr(&self, offset: usize) -> Option<u64> {
        let offset = offset as u64;
        self.sections.iter().find(|s| offset >= s.offset && offset < s.offset + s.size).map(|s| s.vaddr + offset - s.offset)
    }
    fn to_offset(&self, vaddr: u64) -> Option<usize> {
        self.sections.iter().find(|s| vaddr >= s.vaddr && vaddr < s.vaddr + s.size).map(|s| (s.offset + vaddr - s.vaddr) as usize)
    }
}

/// ELF images may keep pointer values only in relocation addends (RELA);
/// PE images and packed ELF relocations (RELR / elfhack) keep them in place.
fn rela_addends(buf: &[u8]) -> HashMap<u64, u64> {
    let shoff = u64_at(buf, 0x28) as usize;
    let shentsize = u16_at(buf, 0x3a) as usize;
    let shnum = u16_at(buf, 0x3c) as usize;
    let mut map = HashMap::new();
    for i in 0..shnum {
        let o = shoff + i * shentsize;
        if u32_at(buf, o + 4) != 4 {
            continue; // SHT_RELA
        }
        let start = u64_at(buf, o + 0x18) as usize;
        let size = u64_at(buf, o + 0x20) as usize;
        let mut r = start;
        while r + 24 <= start + size {
            if u64_at(buf, r + 8) & 0xffff_ffff == 8 {
                map.insert(u64_at(buf, r), u64_at(buf, r + 16)); // R_X86_64_RELATIVE
            }
            r += 24;
        }
    }
    map
}

fn cstring_at(buf: &[u8], offset: usize) -> String {
    let end = buf[offset..].iter().position(|b| *b == 0).map(|p| offset + p).unwrap_or(buf.len());
    buf[offset..end].iter().map(|b| *b as char).collect()
}

#[derive(Clone)]
struct Field {
    offset: usize,
    value: String,
}

struct AppData {
    fields: HashMap<&'static str, Option<Field>>,
    flags_offset: usize,
}

fn find_app_data(buf: &[u8]) -> Result<AppData> {
    let layout = image_layout(buf)?;
    let id_bytes = format!("{FIREFOX_APP_ID}\0");
    let id_bytes = id_bytes.as_bytes();
    let id_addrs: HashSet<u64> = buf.windows(id_bytes.len()).enumerate().filter(|(_, w)| *w == id_bytes).filter_map(|(i, _)| layout.to_vaddr(i)).collect();
    let rela = if layout.kind == Kind::Elf { rela_addends(buf) } else { HashMap::new() };
    // The address stored in a slot (in place, or via RELA).
    let pointer = |slot_offset: usize| -> u64 {
        if slot_offset + 8 > buf.len() {
            return 0;
        }
        let in_place = u64_at(buf, slot_offset);
        if in_place != 0 || layout.kind == Kind::Pe {
            return in_place;
        }
        layout.to_vaddr(slot_offset).and_then(|a| rela.get(&a).copied()).unwrap_or(0)
    };
    let candidates: Vec<usize> = (0..buf.len().saturating_sub(8))
        .step_by(8)
        .filter(|i| {
            let v = pointer(*i);
            v != 0 && id_addrs.contains(&v)
        })
        .filter_map(|i| i.checked_sub(SLOT_ID * 8))
        .collect();
    let digits = regex::Regex::new(r"^\d{14}$").unwrap();
    let version = regex::Regex::new(r"^\d+\.\d+").unwrap();
    for start in candidates {
        let string = |slot: usize| -> Option<Field> {
            let off = layout.to_offset(pointer(start + slot * 8))?;
            Some(Field { offset: off, value: cstring_at(buf, off) })
        };
        let names = [
            ("vendor", SLOT_VENDOR),
            ("name", SLOT_NAME),
            ("remotingName", SLOT_REMOTING),
            ("version", SLOT_VERSION),
            ("buildID", SLOT_BUILD_ID),
            ("crashReporterURL", SLOT_CRASH_URL),
            ("updateURL", SLOT_UPDATE_URL),
        ];
        let fields: HashMap<&'static str, Option<Field>> = names.iter().map(|(k, slot)| (*k, string(*slot))).collect();
        let ok = fields["name"].is_some()
            && fields["remotingName"].is_some()
            && fields["version"].as_ref().is_some_and(|f| version.is_match(&f.value))
            && fields["buildID"].as_ref().is_some_and(|f| digits.is_match(&f.value));
        if ok {
            return Ok(AppData { fields, flags_offset: start + SLOT_FLAGS * 8 });
        }
    }
    bail!("could not find Firefox’s application data in this executable")
}

fn write_cstring(buf: &mut [u8], field: &Field, value: &str) -> Result<()> {
    let bytes = value.as_bytes();
    if bytes.len() > field.value.len() {
        bail!("\"{value}\" is longer than the {} bytes available", field.value.len());
    }
    buf[field.offset..field.offset + field.value.len()].fill(0);
    buf[field.offset..field.offset + bytes.len()].copy_from_slice(bytes);
    Ok(())
}

pub struct AppInfo {
    pub version: String,
    pub build_id: String,
}

/// Writes Cut's identity (each part no longer than the original) and a new
/// build ID (14 digits). A new build ID makes Firefox discard its per-profile
/// cache of compiled interface code, so an updated Cut Browser on the same
/// Firefox version doesn't run stale code.
pub fn patch_app_data(buf: &mut [u8], identity: &Identity, build_id: &str) -> Result<AppInfo> {
    let AppData { fields, flags_offset } = find_app_data(buf)?;
    let field = |k: &str| fields[k].clone().with_context(|| format!("no {k} in the application data"));
    let info = AppInfo { version: field("version")?.value, build_id: build_id.to_string() };
    write_cstring(buf, &field("vendor")?, identity.vendor)?;
    write_cstring(buf, &field("name")?, identity.name)?;
    write_cstring(buf, &field("remotingName")?, identity.remoting_name)?;
    if !build_id.is_empty() {
        if build_id.len() != 14 || !build_id.bytes().all(|b| b.is_ascii_digit()) {
            bail!("build ID must be 14 digits: {build_id}");
        }
        write_cstring(buf, &field("buildID")?, build_id)?;
    }
    // No crash reporter or Mozilla update server: Cut Browser has neither.
    for key in ["crashReporterURL", "updateURL"] {
        if let Some(f) = &fields[key] {
            write_cstring(buf, f, "")?;
        }
    }
    let flags = u32_at(buf, flags_offset) & !NS_XRE_ENABLE_CRASH_REPORTER;
    buf[flags_offset..flags_offset + 4].copy_from_slice(&flags.to_le_bytes());
    Ok(info)
}

// ---------- Windows resources ----------

const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;

/// Icon images in an .ico file: (12-byte directory entry head, image bytes).
fn ico_images(ico: &[u8]) -> Result<Vec<([u8; 12], Vec<u8>)>> {
    let count = u16_at(ico, 4) as usize;
    (0..count)
        .map(|i| {
            let e = 6 + i * 16;
            let size = u32_at(ico, e + 8) as usize;
            let offset = u32_at(ico, e + 12) as usize;
            let data = ico.get(offset..offset + size).context("truncated icon")?.to_vec();
            Ok((ico[e..e + 12].try_into().unwrap(), data))
        })
        .collect()
}

/// Replaces every icon group (keeping the ones `icons` returns None for)
/// and the version strings of a Windows executable.
pub fn rebrand_executable(exe: &[u8], icons: impl Fn(u32) -> Option<Vec<u8>>, strings: &[(&str, String)]) -> Result<Vec<u8>> {
    use editpe::{Image, ResourceData, ResourceEntry, ResourceEntryName, ResourceTable};
    let mut image = Image::parse(exe.to_vec()).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let mut dir = image.resource_directory().cloned().context("no resources")?;

    let id_of = |name: &ResourceEntryName| match name {
        ResourceEntryName::ID(id) => Some(*id),
        _ => None,
    };
    let root = dir.root_mut();
    let mut icon_table: ResourceTable = root.get(ResourceEntryName::ID(RT_ICON)).and_then(|e| e.as_table()).cloned().unwrap_or_default();
    let mut group_table: ResourceTable = root.get(ResourceEntryName::ID(RT_GROUP_ICON)).and_then(|e| e.as_table()).cloned().unwrap_or_default();
    let mut next_id = icon_table.entries().iter().filter_map(|n| id_of(n)).max().unwrap_or(0) + 1;

    let group_names: Vec<ResourceEntryName> = group_table.entries().into_iter().cloned().collect();
    for name in group_names {
        let Some(group_id) = id_of(&name) else { continue };
        let Some(ico) = icons(group_id) else { continue };
        let images = ico_images(&ico)?;
        let langs = group_table.get_mut(&name).and_then(|e| e.as_table_mut()).context("icon group isn't a table")?;
        let lang_names: Vec<ResourceEntryName> = langs.entries().into_iter().cloned().collect();
        for lang in lang_names {
            let old = langs.get(&lang).and_then(|e| e.as_data()).map(|d| d.data().to_vec()).unwrap_or_default();
            // Drop the icons the old group pointed at.
            if old.len() >= 6 {
                for i in 0..u16_at(&old, 4) as usize {
                    if old.len() >= 6 + i * 14 + 14 {
                        icon_table.remove(ResourceEntryName::ID(u16_at(&old, 6 + i * 14 + 12) as u32));
                    }
                }
            }
            let mut group = vec![0u8, 0, 1, 0];
            group.extend_from_slice(&(images.len() as u16).to_le_bytes());
            for (head, data) in &images {
                let id = next_id;
                next_id += 1;
                let mut inner = ResourceTable::default();
                let mut resource = ResourceData::default();
                resource.set_data(data.clone());
                inner.insert(lang.clone(), ResourceEntry::Data(resource));
                icon_table.insert(ResourceEntryName::ID(id), ResourceEntry::Table(inner));
                group.extend_from_slice(head);
                group.extend_from_slice(&(id as u16).to_le_bytes());
            }
            let mut resource = ResourceData::default();
            resource.set_data(group);
            langs.insert(lang.clone(), ResourceEntry::Data(resource));
        }
    }
    root.insert(ResourceEntryName::ID(RT_ICON), ResourceEntry::Table(icon_table));
    root.insert(ResourceEntryName::ID(RT_GROUP_ICON), ResourceEntry::Table(group_table));

    if let Some(mut info) = dir.get_version_info().map_err(|e| anyhow::anyhow!("{e:?}"))? {
        for table in info.strings.iter_mut() {
            for (key, value) in strings {
                table.strings.insert(key.to_string(), value.clone());
            }
        }
        dir.set_version_info(&info).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    }
    image.set_resource_directory(dir).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    Ok(image.data().to_vec())
}

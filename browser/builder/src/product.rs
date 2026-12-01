//! Names and identifiers shared by every Cut Browser package.

pub const NAME: &str = "Cut Browser";
pub const VENDOR: &str = "Cut";
/// Cut Browser's own version (browser/builder/Cargo.toml); the Firefox base is reported separately.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DESCRIPTION: &str = "A private web browser with Cut Search built in.";
/// Package, command and desktop-file name on Linux.
pub const LINUX_NAME: &str = "cut-browser";

/// Compiled into the executable in place of Mozilla/Firefox/firefox. Each
/// must fit in the space of the original string (7 characters).
///  - vendor "" and name "Cut": profiles live in %APPDATA%\Cut and ~/.cut
///  - remoting name "cut": single-instance name, and the window class on Linux
pub struct Identity {
    pub vendor: &'static str,
    pub name: &'static str,
    pub remoting_name: &'static str,
}

pub const IDENTITY: Identity = Identity { vendor: "", name: "Cut", remoting_name: "cut" };

/// Each Cut Browser build gets its own build ID (UTC time, 14 digits).
pub fn build_stamp() -> String {
    chrono::Utc::now().format("%Y%m%d%H%M%S").to_string()
}

/// application.ini isn't read by the browser (its identity is compiled in),
/// but tools do read it, so it describes Cut Browser too.
pub fn app_ini(original: &str, build_id: &str) -> String {
    let keep = |key: &str| original.lines().find_map(|l| l.strip_prefix(&format!("{key}="))).unwrap_or("").trim_end_matches('\r').to_string();
    let build_id = if build_id.is_empty() { keep("BuildID") } else { build_id.to_string() };
    format!(
        "; Cut Browser. The browser doesn't read this file; its identity is built
; into the executable. It is here for tools that report version details.
[App]
Vendor={VENDOR}
Name={}
RemotingName={}
Version={}
BuildID={build_id}
SourceRepository={}
SourceStamp={}
ID={}

[Gecko]
MinVersion={}
MaxVersion={}

[XRE]
EnableProfileMigrator=1

[Crash Reporter]
Enabled=0
",
        IDENTITY.name,
        IDENTITY.remoting_name,
        keep("Version"),
        keep("SourceRepository"),
        keep("SourceStamp"),
        keep("ID"),
        keep("MinVersion"),
        keep("MaxVersion"),
    )
}

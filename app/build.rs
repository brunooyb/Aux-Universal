// Compiles res/auxplayer.rc (icon, manifest, and version information from Cargo.toml) with the
// Windows SDK's rc.exe and links it into the app. Without rc.exe on PATH (see scripts/env.ps1)
// the build continues without them.
use std::path::PathBuf;
use std::process::Command;

fn main() {
    for f in ["res/auxplayer.rc", "res/auxplayer.manifest", "res/auxplayer.ico", "Cargo.toml"] {
        println!("cargo:rerun-if-changed={f}");
    }
    // The DLLs the app links to load from System32 only, never from the folder it was downloaded to.
    println!("cargo:rustc-link-arg-bin=aux-universal=/DEPENDENTLOADFLAG:0x800");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let version = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let parts: Vec<u16> = version.split('.').map(|p| p.parse().expect("MAJOR.MINOR.PATCH")).collect();
    let [major, minor, patch] = parts[..] else { panic!("the version must be MAJOR.MINOR.PATCH") };
    let info = format!(
        r#"1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "FileDescription", "Aux Universal"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "aux-universal"
            VALUE "OriginalFilename", "aux-universal.exe"
            VALUE "ProductName", "Aux Universal"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#
    );
    std::fs::write(out_dir.join("version.rc"), info).expect("write version.rc");
    let out = out_dir.join("auxplayer.res");
    let ok = Command::new("rc.exe")
        .args(["/nologo", "/i"])
        .arg(&out_dir)
        .arg("/fo")
        .arg(&out)
        .arg("res/auxplayer.rc")
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        println!("cargo:rustc-link-arg-bin=aux-universal={}", out.display());
        // The manifest comes from the resource file; the linker must not add its own.
        println!("cargo:rustc-link-arg-bin=aux-universal=/MANIFEST:NO");
    } else {
        println!("cargo:warning=rc.exe not found or failed: aux-universal.exe is built without its icon, manifest and version");
    }
}

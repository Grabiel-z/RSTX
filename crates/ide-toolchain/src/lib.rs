use std::{
    collections::BTreeMap,
    io::{self, Read, Seek},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use directories::ProjectDirs;
use flate2::read::GzDecoder;
use serde::Deserialize;

mod tools;
pub use tools::*;

#[derive(Clone, Debug)]
pub struct DataDirectories {
    pub root: PathBuf,
    pub bin: PathBuf,
    pub cache: PathBuf,
    pub themes: PathBuf,
}

impl DataDirectories {
    pub fn initialize() -> Result<Self> {
        let project = ProjectDirs::from("org", "RustlangIDE", "RustlangIDE")
            .context("the operating system did not provide an application data directory")?;
        let root = project.data_dir().to_path_buf();
        let directories = Self {
            bin: root.join("bin"),
            cache: root.join("cache"),
            themes: root.join("themes"),
            root,
        };
        for path in [
            &directories.root,
            &directories.bin,
            &directories.cache,
            &directories.themes,
        ] {
            std::fs::create_dir_all(path).with_context(|| {
                format!("could not create IDE data directory {}", path.display())
            })?;
        }
        Ok(directories)
    }

    pub fn rust_analyzer_path(&self) -> PathBuf {
        let filename = if cfg!(windows) {
            "rust-analyzer.exe"
        } else {
            "rust-analyzer"
        };
        self.bin.join(filename)
    }
}

#[derive(Deserialize)]
struct Release {
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

pub fn rust_analyzer_asset_name(os: &str, arch: &str) -> Result<String> {
    let target = match (os, arch) {
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        _ => bail!("rust-analyzer has no supported release mapping for {os}/{arch}"),
    };
    Ok(format!("rust-analyzer-{target}.gz"))
}

pub fn codelldb_asset_name(os: &str, arch: &str) -> Result<String> {
    let platform = match (os, arch) {
        ("linux", "x86_64") => "linux-x64",
        ("linux", "aarch64") => "linux-arm64",
        ("macos", "x86_64") => "darwin-x64",
        ("macos", "aarch64") => "darwin-arm64",
        ("windows", "x86_64") => "win32-x64",
        _ => bail!("CodeLLDB has no supported release mapping for {os}/{arch}"),
    };
    Ok(format!("codelldb-{platform}.vsix"))
}

fn extract_codelldb_archive<R: Read + Seek>(
    archive: R,
    staging: &Path,
    expected_adapter: &str,
) -> Result<()> {
    let result = (|| -> Result<()> {
        if staging.exists() {
            std::fs::remove_dir_all(staging)
                .context("could not clear CodeLLDB staging directory")?;
        }
        std::fs::create_dir_all(staging).context("could not create CodeLLDB staging directory")?;
        let mut zip = zip::ZipArchive::new(archive).context("invalid CodeLLDB VSIX archive")?;
        let mut extracted = 0usize;
        for index in 0..zip.len() {
            let mut entry = zip
                .by_index(index)
                .context("invalid CodeLLDB archive entry")?;
            let name = entry.name().to_owned();
            let Some(relative) = name.strip_prefix("extension/") else {
                continue;
            };
            if entry.is_dir()
                || relative.contains('\\')
                || !["adapter/", "lldb/", "bin/", "lang_support/"]
                    .iter()
                    .any(|prefix| relative.starts_with(prefix))
            {
                continue;
            }
            let path = Path::new(relative);
            if path
                .components()
                .any(|part| !matches!(part, std::path::Component::Normal(_)))
            {
                continue;
            }
            if entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000)
            {
                continue;
            }
            let output = staging.join(path);
            if let Some(parent) = output.parent() {
                std::fs::create_dir_all(parent)
                    .context("could not create CodeLLDB asset directory")?;
            }
            let mut target =
                std::fs::File::create(&output).context("could not create CodeLLDB asset")?;
            io::copy(&mut entry, &mut target).context("could not extract CodeLLDB asset")?;
            target
                .sync_all()
                .context("could not flush CodeLLDB asset")?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let executable = entry.unix_mode().is_some_and(|mode| mode & 0o111 != 0)
                    || path == Path::new(expected_adapter);
                std::fs::set_permissions(
                    &output,
                    std::fs::Permissions::from_mode(if executable { 0o755 } else { 0o644 }),
                )
                .context("could not set CodeLLDB asset permissions")?;
            }
            extracted += 1;
        }
        if extracted == 0 {
            bail!("CodeLLDB archive contained no adapter assets");
        }
        let expected = staging.join(expected_adapter);
        if !expected.is_file() {
            bail!("CodeLLDB release omitted the adapter executable");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&expected, std::fs::Permissions::from_mode(0o755))
                .context("could not mark CodeLLDB executable")?;
        }
        if !staging.join("lang_support").is_dir() || !staging.join("lang_support/rust.py").is_file()
        {
            bail!("CodeLLDB release omitted Rust language support scripts");
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(staging);
    }
    result
}

fn download_to_part<R: Read>(mut source: R, part: &Path) -> Result<()> {
    if part.exists() {
        std::fs::remove_file(part).context("could not remove stale download partial")?;
    }
    let result = (|| -> Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(part)
            .context("could not create download partial")?;
        io::copy(&mut source, &mut file).context("download response was interrupted")?;
        file.sync_all()
            .context("could not flush download partial")?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(part);
    }
    result
}

fn activate_staging(staging: &Path, destination: &Path, backup: &Path) -> Result<()> {
    if backup.exists() {
        bail!("CodeLLDB backup path already exists");
    }
    let had_install = destination.exists();
    if had_install {
        std::fs::rename(destination, backup)
            .context("could not preserve previous CodeLLDB install")?;
    }
    if let Err(error) = std::fs::rename(staging, destination) {
        if had_install {
            let _ = std::fs::rename(backup, destination);
        }
        return Err(error).context("could not activate CodeLLDB install");
    }
    if had_install {
        std::fs::remove_dir_all(backup).context("could not remove previous CodeLLDB install")?;
    }
    Ok(())
}

fn extract_rust_analyzer<R: Read>(archive: R, binary_part: &Path) -> Result<()> {
    let result = (|| -> Result<()> {
        let mut decoder = GzDecoder::new(archive);
        let mut binary = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(binary_part)
            .context("could not create temporary executable")?;
        io::copy(&mut decoder, &mut binary)
            .context("could not extract rust-analyzer executable")?;
        binary
            .sync_all()
            .context("could not flush rust-analyzer executable")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(binary_part, std::fs::Permissions::from_mode(0o755))
                .context("could not mark rust-analyzer executable")?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(binary_part);
    }
    result
}

fn codelldb_install_complete(destination: &Path) -> bool {
    if !destination.join("lang_support/rust.py").is_file() {
        return false;
    }
    let server = destination.join(if cfg!(windows) {
        "lldb/bin/lldb-server.exe"
    } else {
        "lldb/bin/lldb-server"
    });
    if !server.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::metadata(&server)
            .map(|metadata| metadata.permissions().mode() & 0o111 == 0)
            .unwrap_or(true)
        {
            return false;
        }
    }
    true
}

pub fn install_codelldb(directories: &DataDirectories) -> Result<PathBuf> {
    let destination = directories.bin.join("codelldb");
    let adapter = destination.join(if cfg!(windows) {
        "adapter/codelldb.exe"
    } else {
        "adapter/codelldb"
    });
    if adapter.is_file() && codelldb_install_complete(&destination) {
        return Ok(adapter);
    }
    let asset_name = codelldb_asset_name(std::env::consts::OS, std::env::consts::ARCH)?;
    let client = reqwest::blocking::Client::builder()
        .user_agent("RustlangIDE/1.0 (CodeLLDB provisioning)")
        .build()
        .context("could not create CodeLLDB release client")?;
    let release: Release = client
        .get("https://api.github.com/repos/vadimcn/codelldb/releases/latest")
        .send()
        .context("could not fetch CodeLLDB release")?
        .error_for_status()
        .context("CodeLLDB release API returned an error")?
        .json()
        .context("could not decode CodeLLDB release")?;
    let asset = release
        .assets
        .into_iter()
        .find(|asset| asset.name == asset_name)
        .with_context(|| format!("CodeLLDB release has no {asset_name}"))?;
    let archive_part = directories.bin.join("codelldb.vsix.part");
    let staging = directories.bin.join("codelldb.part");
    let result = (|| -> Result<()> {
        let mut response = client
            .get(asset.browser_download_url)
            .send()
            .context("could not download CodeLLDB")?
            .error_for_status()
            .context("CodeLLDB download returned an error")?;
        download_to_part(&mut response, &archive_part)
            .context("could not save CodeLLDB archive")?;
        let archive =
            std::fs::File::open(&archive_part).context("could not reopen CodeLLDB archive")?;
        extract_codelldb_archive(
            archive,
            &staging,
            if cfg!(windows) {
                "adapter/codelldb.exe"
            } else {
                "adapter/codelldb"
            },
        )?;
        let backup = directories.bin.join("codelldb.previous");
        activate_staging(&staging, &destination, &backup)?;
        Ok(())
    })();
    let _ = std::fs::remove_file(archive_part);
    if result.is_err() {
        let _ = std::fs::remove_dir_all(staging);
    }
    result?;
    Ok(adapter)
}

/// Downloads the official release without touching the final executable until decompression succeeds.
/// Call this from a background executor because the HTTP client is blocking.
pub fn install_rust_analyzer(directories: &DataDirectories) -> Result<PathBuf> {
    let destination = directories.rust_analyzer_path();
    if destination.is_file() {
        return Ok(destination);
    }
    let asset_name = rust_analyzer_asset_name(std::env::consts::OS, std::env::consts::ARCH)?;
    let client = reqwest::blocking::Client::builder()
        .user_agent("RustlangIDE/1.0 (rust-analyzer provisioning)")
        .build()
        .context("could not create release download client")?;
    let release: Release = client
        .get("https://api.github.com/repos/rust-lang/rust-analyzer/releases/latest")
        .send()
        .context("could not fetch rust-analyzer release metadata")?
        .error_for_status()
        .context("GitHub returned an error for rust-analyzer release metadata")?
        .json()
        .context("could not decode rust-analyzer release metadata")?;
    let asset = release
        .assets
        .into_iter()
        .find(|asset| asset.name == asset_name)
        .with_context(|| format!("official release does not contain {asset_name}"))?;

    let archive_part = destination.with_extension("gz.part");
    let binary_part = destination.with_extension("part");
    if binary_part.exists() {
        std::fs::remove_file(&binary_part)
            .context("could not remove stale rust-analyzer partial")?;
    }
    let result = (|| -> Result<()> {
        let mut response = client
            .get(asset.browser_download_url)
            .send()
            .context("could not download rust-analyzer")?
            .error_for_status()
            .context("rust-analyzer download returned an error")?;
        download_to_part(&mut response, &archive_part)
            .context("could not save rust-analyzer archive")?;

        let source =
            std::fs::File::open(&archive_part).context("could not reopen downloaded archive")?;
        extract_rust_analyzer(source, &binary_part)?;
        std::fs::rename(&binary_part, &destination).with_context(|| {
            format!(
                "could not install rust-analyzer at {}",
                destination.display()
            )
        })?;
        Ok(())
    })();
    let _ = std::fs::remove_file(&archive_part);
    if result.is_err() {
        let _ = std::fs::remove_file(&binary_part);
    }
    result?;
    Ok(destination)
}

/// Finds declared dependencies and their latest stable crates.io version, using a local cache.
pub async fn dependency_versions(
    directories: &DataDirectories,
    manifest: &str,
) -> Result<Vec<(String, String, String)>> {
    let value: toml::Value = toml::from_str(manifest).context("invalid Cargo.toml")?;
    let dependencies = dependency_requirements(&value);
    let client = reqwest::Client::builder()
        .user_agent("RustlangIDE/1.0 (dependency version lookup)")
        .build()
        .context("could not create crates.io client")?;
    let mut output = Vec::new();
    for (name, requirement) in dependencies {
        let cache = directories
            .cache
            .join(format!("crate-{}.json", name.replace('/', "_")));
        let cached = std::fs::read(&cache)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<CachedCrateResponse>(&bytes).ok());
        let now = now_unix_seconds();
        let metadata = match cached
            .clone()
            .filter(|cached| cache_is_fresh(cached.fetched_at, now))
        {
            Some(cached) => cached.response,
            None => {
                let downloaded: Result<CrateResponse> = async {
                    client
                        .get(format!("https://crates.io/api/v1/crates/{name}"))
                        .send()
                        .await
                        .context("crates.io request failed")?
                        .error_for_status()
                        .context("crates.io returned an error")?
                        .json()
                        .await
                        .context("invalid crates.io response")
                }
                .await;
                let (value, refreshed) = match downloaded {
                    Ok(value) => (value, true),
                    Err(_) if let Some(cached) = cached => (cached.response, false),
                    Err(error) => return Err(error),
                };
                if refreshed
                    && let Ok(bytes) = serde_json::to_vec(&CachedCrateResponse {
                        fetched_at: now,
                        response: value.clone(),
                    })
                {
                    let part = cache.with_extension("json.part");
                    if std::fs::write(&part, bytes).is_ok() {
                        let _ = std::fs::rename(part, &cache);
                    }
                }
                value
            }
        };
        output.push((name, requirement, metadata.krate.max_stable_version));
    }
    Ok(output)
}

fn dependency_requirements(value: &toml::Value) -> Vec<(String, String)> {
    let workspace = value
        .get("workspace")
        .and_then(|workspace| workspace.get("dependencies"))
        .and_then(toml::Value::as_table);
    let mut requirements = BTreeMap::new();
    let mut add_table = |table: Option<&toml::map::Map<String, toml::Value>>| {
        if let Some(table) = table {
            for (name, specification) in table {
                let requirement = specification
                    .as_str()
                    .or_else(|| specification.get("version").and_then(toml::Value::as_str))
                    .or_else(|| {
                        (specification
                            .get("workspace")
                            .and_then(toml::Value::as_bool)
                            == Some(true))
                        .then(|| workspace?.get(name)?.get("version")?.as_str())
                        .flatten()
                    })
                    .unwrap_or("*")
                    .to_owned();
                requirements.entry(name.clone()).or_insert(requirement);
            }
        }
    };
    add_table(value.get("dependencies").and_then(toml::Value::as_table));
    add_table(
        value
            .get("dev-dependencies")
            .and_then(toml::Value::as_table),
    );
    add_table(
        value
            .get("build-dependencies")
            .and_then(toml::Value::as_table),
    );
    add_table(workspace);
    if let Some(targets) = value.get("target").and_then(toml::Value::as_table) {
        for target in targets.values() {
            add_table(target.get("dependencies").and_then(toml::Value::as_table));
            add_table(
                target
                    .get("dev-dependencies")
                    .and_then(toml::Value::as_table),
            );
            add_table(
                target
                    .get("build-dependencies")
                    .and_then(toml::Value::as_table),
            );
        }
    }
    requirements.into_iter().collect()
}

#[derive(Clone, Deserialize, serde::Serialize)]
struct CrateResponse {
    #[serde(rename = "crate")]
    krate: CrateMetadata,
}
#[derive(Clone, Deserialize, serde::Serialize)]
struct CachedCrateResponse {
    fetched_at: u64,
    response: CrateResponse,
}
#[derive(Clone, Deserialize, serde::Serialize)]
struct CrateMetadata {
    max_stable_version: String,
}

fn now_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn cache_is_fresh(fetched_at: u64, now: u64) -> bool {
    now.saturating_sub(fetched_at) < 86_400
}

#[cfg(test)]
mod tests {
    use super::{
        activate_staging, cache_is_fresh, codelldb_asset_name, dependency_requirements,
        download_to_part, extract_codelldb_archive, extract_rust_analyzer,
        rust_analyzer_asset_name,
    };
    use std::io::{Cursor, Write};

    #[test]
    fn maps_supported_platforms_to_official_assets() {
        assert_eq!(
            rust_analyzer_asset_name("linux", "x86_64").expect("linux release"),
            "rust-analyzer-x86_64-unknown-linux-gnu.gz"
        );
        assert_eq!(
            rust_analyzer_asset_name("macos", "aarch64").expect("macOS release"),
            "rust-analyzer-aarch64-apple-darwin.gz"
        );
        assert!(rust_analyzer_asset_name("freebsd", "x86_64").is_err());
        assert_eq!(
            codelldb_asset_name("linux", "x86_64").expect("linux CodeLLDB release"),
            "codelldb-linux-x64.vsix"
        );
        assert_eq!(
            codelldb_asset_name("macos", "aarch64").expect("macOS CodeLLDB release"),
            "codelldb-darwin-arm64.vsix"
        );
        assert!(codelldb_asset_name("windows", "aarch64").is_err());
    }

    #[test]
    fn parses_dependency_kinds_workspace_and_target_tables() {
        let manifest: toml::Value = toml::from_str(
            r#"
[workspace.dependencies]
serde = { version = "1.0", features = ["derive"] }
[dependencies]
serde = { workspace = true }
regex = "1.2"
[dev-dependencies]
tempfile = "3"
[build-dependencies]
cc = "1"
[target.'cfg(unix)'.dependencies]
libc = "0.2"
"#,
        )
        .expect("manifest parses");
        let dependencies = dependency_requirements(&manifest);
        assert!(dependencies.contains(&("serde".to_owned(), "1.0".to_owned())));
        assert!(dependencies.contains(&("regex".to_owned(), "1.2".to_owned())));
        assert!(dependencies.contains(&("tempfile".to_owned(), "3".to_owned())));
        assert!(dependencies.contains(&("cc".to_owned(), "1".to_owned())));
        assert!(dependencies.contains(&("libc".to_owned(), "0.2".to_owned())));
    }

    #[test]
    fn dependency_cache_expires_after_one_day_and_handles_clock_skew() {
        assert!(cache_is_fresh(100, 86_499));
        assert!(!cache_is_fresh(100, 86_500));
        assert!(cache_is_fresh(200, 100));
    }

    #[test]
    fn extracts_only_safe_codelldb_assets_and_rejects_corrupt_archives() {
        let temp = tempfile::tempdir().expect("temporary extraction directory");
        let archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let mut archive = archive;
        let options = zip::write::SimpleFileOptions::default();
        archive
            .start_file("extension/adapter/codelldb", options)
            .expect("adapter entry");
        archive
            .write_all(b"debug-adapter")
            .expect("adapter payload");
        archive
            .start_file("extension/lldb/liblldb.so", options)
            .expect("library entry");
        archive.write_all(b"lldb").expect("library payload");
        #[cfg(unix)]
        let server_options = options.unix_permissions(0o755);
        #[cfg(not(unix))]
        let server_options = options;
        archive
            .start_file("extension/lldb/bin/lldb-server", server_options)
            .expect("lldb server entry");
        archive.write_all(b"server").expect("lldb server payload");
        archive
            .start_file("extension/lang_support/rust.py", options)
            .expect("rust support entry");
        archive.write_all(b"support").expect("rust support payload");
        archive
            .start_file("extension/adapter/../../outside", options)
            .expect("malicious entry");
        archive.write_all(b"escape").expect("malicious payload");
        let bytes = archive.finish().expect("finish VSIX").into_inner();
        let staging = temp.path().join("stage");
        extract_codelldb_archive(Cursor::new(bytes), &staging, "adapter/codelldb")
            .expect("safe assets should extract");
        assert_eq!(
            std::fs::read(staging.join("adapter/codelldb")).expect("adapter file"),
            b"debug-adapter"
        );
        assert_eq!(
            std::fs::read(staging.join("lldb/liblldb.so")).expect("lldb library"),
            b"lldb"
        );
        assert_eq!(
            std::fs::read(staging.join("lang_support/rust.py")).expect("rust support"),
            b"support"
        );
        assert!(!temp.path().join("outside").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(staging.join("adapter/codelldb"))
                .expect("adapter metadata")
                .permissions()
                .mode();
            assert_ne!(mode & 0o111, 0, "adapter should be executable");
            let server_mode = std::fs::metadata(staging.join("lldb/bin/lldb-server"))
                .expect("lldb server metadata")
                .permissions()
                .mode();
            assert_ne!(
                server_mode & 0o111,
                0,
                "executable archive entries must keep their executable mode"
            );
        }

        let corrupt_stage = temp.path().join("corrupt-stage");
        assert!(
            extract_codelldb_archive(
                Cursor::new(b"not a zip"),
                &corrupt_stage,
                "adapter/codelldb"
            )
            .is_err()
        );
        assert!(
            !corrupt_stage.exists(),
            "failed extraction should remove staging"
        );
    }

    #[test]
    fn rust_analyzer_gzip_extraction_cleans_corrupt_parts_and_marks_valid_binary_executable() {
        let temp = tempfile::tempdir().expect("temporary extraction directory");
        let part = temp.path().join("rust-analyzer.part");
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder
            .write_all(b"rust-analyzer binary")
            .expect("write gzip");
        extract_rust_analyzer(Cursor::new(encoder.finish().expect("finish gzip")), &part)
            .expect("valid gzip should extract");
        assert_eq!(
            std::fs::read(&part).expect("extracted binary"),
            b"rust-analyzer binary"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&part)
                .expect("binary metadata")
                .permissions()
                .mode();
            assert_ne!(mode & 0o111, 0, "rust-analyzer should be executable");
        }

        let corrupt = temp.path().join("corrupt.part");
        assert!(extract_rust_analyzer(Cursor::new(b"invalid gzip"), &corrupt).is_err());
        assert!(!corrupt.exists(), "corrupt gzip should not leave a partial");
    }

    #[test]
    fn failed_codelldb_activation_restores_the_previous_install() {
        let temp = tempfile::tempdir().expect("temporary activation directory");
        let destination = temp.path().join("codelldb");
        let staging = temp.path().join("missing-stage");
        let backup = temp.path().join("backup");
        std::fs::create_dir_all(&destination).expect("old install directory");
        std::fs::write(destination.join("old"), b"old install").expect("old adapter asset");
        assert!(activate_staging(&staging, &destination, &backup).is_err());
        assert_eq!(
            std::fs::read(destination.join("old")).expect("previous install restored"),
            b"old install"
        );
        assert!(!backup.exists());
    }

    #[test]
    fn interrupted_download_removes_partial_file() {
        struct Interrupted(bool);
        impl std::io::Read for Interrupted {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                if !self.0 {
                    self.0 = true;
                    buffer[..7].copy_from_slice(b"partial");
                    return Ok(7);
                }
                Err(std::io::Error::other("connection interrupted"))
            }
        }

        let temp = tempfile::tempdir().expect("temporary download directory");
        let part = temp.path().join("release.gz.part");
        assert!(download_to_part(Interrupted(false), &part).is_err());
        assert!(!part.exists(), "failed download must not leave a partial");
    }
}

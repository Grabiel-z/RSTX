use std::{io, path::PathBuf};

use anyhow::{Context, Result, bail};
use directories::ProjectDirs;
use flate2::read::GzDecoder;
use serde::Deserialize;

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

pub fn install_codelldb(directories: &DataDirectories) -> Result<PathBuf> {
    let destination = directories.bin.join("codelldb");
    let adapter = destination.join(if cfg!(windows) {
        "adapter/codelldb.exe"
    } else {
        "adapter/codelldb"
    });
    if adapter.is_file() {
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
        std::fs::create_dir_all(&staging).context("could not create CodeLLDB staging directory")?;
        let mut response = client
            .get(asset.browser_download_url)
            .send()
            .context("could not download CodeLLDB")?
            .error_for_status()
            .context("CodeLLDB download returned an error")?;
        let mut file = std::fs::File::create(&archive_part)
            .context("could not create temporary CodeLLDB archive")?;
        io::copy(&mut response, &mut file).context("could not save CodeLLDB archive")?;
        drop(file);
        let archive =
            std::fs::File::open(&archive_part).context("could not reopen CodeLLDB archive")?;
        let mut zip = zip::ZipArchive::new(archive).context("invalid CodeLLDB VSIX archive")?;
        let mut extracted = 0usize;
        for index in 0..zip.len() {
            let mut entry = zip
                .by_index(index)
                .context("invalid CodeLLDB archive entry")?;
            let name = entry.name().to_owned();
            if !name.starts_with("extension/") || entry.is_dir() {
                continue;
            }
            let relative = name.strip_prefix("extension/").unwrap_or(&name);
            let keep = relative.starts_with("adapter/")
                || relative.starts_with("lldb/")
                || relative.starts_with("bin/");
            if !keep {
                continue;
            }
            let path = std::path::Path::new(relative);
            if path
                .components()
                .any(|part| !matches!(part, std::path::Component::Normal(_)))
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
            extracted += 1;
        }
        if extracted == 0 {
            bail!("CodeLLDB archive contained no adapter assets");
        }
        let expected_adapter = staging.join(if cfg!(windows) {
            "adapter/codelldb.exe"
        } else {
            "adapter/codelldb"
        });
        if !expected_adapter.is_file() {
            bail!("CodeLLDB release omitted the adapter executable");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let executable = staging.join("adapter/codelldb");
            if executable.is_file() {
                std::fs::set_permissions(executable, std::fs::Permissions::from_mode(0o755))
                    .context("could not mark CodeLLDB executable")?;
            }
        }
        if destination.exists() {
            std::fs::remove_dir_all(&destination)
                .context("could not replace previous CodeLLDB install")?;
        }
        std::fs::rename(&staging, &destination).context("could not activate CodeLLDB install")?;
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
    let result = (|| -> Result<()> {
        let mut response = client
            .get(asset.browser_download_url)
            .send()
            .context("could not download rust-analyzer")?
            .error_for_status()
            .context("rust-analyzer download returned an error")?;
        let mut archive = std::fs::File::create(&archive_part)
            .with_context(|| format!("could not create {}", archive_part.display()))?;
        io::copy(&mut response, &mut archive).context("could not save rust-analyzer archive")?;
        drop(archive);

        let source =
            std::fs::File::open(&archive_part).context("could not reopen downloaded archive")?;
        let mut decoder = GzDecoder::new(source);
        let mut binary =
            std::fs::File::create(&binary_part).context("could not create temporary executable")?;
        io::copy(&mut decoder, &mut binary)
            .context("could not extract rust-analyzer executable")?;
        drop(binary);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&binary_part, std::fs::Permissions::from_mode(0o755))
                .context("could not mark rust-analyzer executable")?;
        }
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
    let Some(dependencies) = value.get("dependencies").and_then(toml::Value::as_table) else {
        return Ok(Vec::new());
    };
    let client = reqwest::Client::builder()
        .user_agent("RustlangIDE/1.0 (dependency version lookup)")
        .build()
        .context("could not create crates.io client")?;
    let mut output = Vec::new();
    for (name, specification) in dependencies {
        let requirement = specification
            .as_str()
            .or_else(|| specification.get("version").and_then(toml::Value::as_str))
            .unwrap_or("*")
            .to_owned();
        let cache = directories
            .cache
            .join(format!("crate-{}.json", name.replace('/', "_")));
        let metadata = if cache.is_file() {
            std::fs::read(&cache)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<CrateResponse>(&bytes).ok())
        } else {
            None
        };
        let metadata = match metadata {
            Some(value) => value,
            None => {
                let value: CrateResponse = client
                    .get(format!("https://crates.io/api/v1/crates/{name}"))
                    .send()
                    .await
                    .context("crates.io request failed")?
                    .error_for_status()
                    .context("crates.io returned an error")?
                    .json()
                    .await
                    .context("invalid crates.io response")?;
                if let Ok(bytes) = serde_json::to_vec(&value) {
                    let part = cache.with_extension("json.part");
                    if std::fs::write(&part, bytes).is_ok() {
                        let _ = std::fs::rename(part, &cache);
                    }
                }
                value
            }
        };
        output.push((name.clone(), requirement, metadata.krate.max_stable_version));
    }
    Ok(output)
}

#[derive(Deserialize, serde::Serialize)]
struct CrateResponse {
    #[serde(rename = "crate")]
    krate: CrateMetadata,
}
#[derive(Deserialize, serde::Serialize)]
struct CrateMetadata {
    max_stable_version: String,
}

#[cfg(test)]
mod tests {
    use super::{codelldb_asset_name, rust_analyzer_asset_name};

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
}

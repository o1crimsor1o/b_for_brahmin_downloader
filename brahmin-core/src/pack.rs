//! Curated-pack payload identities and incremental upload planning.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{integrity::is_sha256, manifest::is_relative_path};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallRoot {
    Game,
    Documents,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackFile {
    pub root: InstallRoot,
    pub destination: String,
    pub sha256: String,
    pub size_bytes: u64,
}

impl PackFile {
    pub fn payload_path(&self) -> String {
        format!("pack/payloads/{}", self.sha256)
    }
}

/// The wire manifest for the file-transfer prototype.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackManifest {
    pub schema_version: u32,
    pub pack_id: String,
    pub version: String,
    pub files: Vec<PackFile>,
    #[serde(default)]
    pub archives: ArchiveLists,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub nsfw_mods: BTreeMap<String, Vec<String>>,
    /// Game destinations owned by each mod, including shared dependencies.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mod_files: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub xscal: Vec<XscalBundle>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct XscalBundle {
    pub name: String,
    pub consumers: Vec<String>,
    pub tested_versions: String,
    pub files: Vec<String>,
    pub builds: Vec<XscalBuild>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct XscalBuild {
    pub storefront: String,
    pub executable_version: String,
    pub address_library: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveLists {
    #[serde(default)]
    pub archive2: Vec<String>,
    #[serde(default)]
    pub index: Vec<String>,
}

impl ArchiveLists {
    pub fn snippet(&self) -> String {
        let mut text = String::from("[Archive]\r\nbInvalidateOlderFiles=1\r\n");
        for (key, names) in [
            ("sResourceArchive2List", &self.archive2),
            ("sResourceIndexFileList", &self.index),
        ] {
            if !names.is_empty() {
                text.push_str(&format!("{key}={}\r\n", names.join(",")));
            }
        }
        text
    }
}

impl PackManifest {
    /// Return the install selection while keeping archive metadata in master order.
    pub fn select(mut self, opted_in: &BTreeSet<String>) -> Result<Self> {
        self.validate()?;
        let mut skipped = BTreeSet::new();
        let mut required = BTreeSet::new();
        for (name, paths) in std::mem::take(&mut self.nsfw_mods) {
            let destinations = paths.into_iter().map(|path| path.to_uppercase());
            if opted_in.contains(&name) {
                required.extend(destinations);
            } else {
                skipped.extend(destinations);
                self.mod_files.remove(&name);
            }
        }
        skipped.retain(|path| !required.contains(path));
        self.files.retain(|file| {
            file.root != InstallRoot::Game || !skipped.contains(&file.destination.to_uppercase())
        });
        self.retain_mod_files(|path| !skipped.contains(&path.to_uppercase()));
        self.xscal.retain(|bundle| {
            bundle
                .files
                .iter()
                .any(|path| !skipped.contains(&path.to_uppercase()))
        });
        let keep_archive =
            |name: &String| !skipped.contains(&format!("DATA/{}", name.to_uppercase()));
        self.archives.archive2.retain(keep_archive);
        self.archives.index.retain(keep_archive);
        self.validate()?;
        Ok(self)
    }

    pub fn resolve_xscal(mut self, storefront: &str, version: &str) -> Result<Self> {
        self.validate()?;
        let mut libraries = BTreeSet::new();
        let mut matched = BTreeSet::new();
        for bundle in &mut self.xscal {
            let build = bundle.builds.iter().find(|build|
                build.storefront == storefront && build.executable_version == version)
                .ok_or_else(|| anyhow::anyhow!(
                    "xScal bundle {} has no match for {storefront} {version}. Affected mods: {}. The installed pack was left alone.",
                    bundle.name, bundle.consumers.join(", ")
                ))?;
            libraries.extend(
                bundle
                    .builds
                    .iter()
                    .map(|build| build.address_library.to_uppercase()),
            );
            matched.insert(build.address_library.to_uppercase());
            bundle.builds = vec![build.clone()];
        }
        let keep_library = |path: &str| {
            let path = path.to_uppercase();
            !libraries.contains(&path) || matched.contains(&path)
        };
        for bundle in &mut self.xscal {
            bundle.files.retain(|path| keep_library(path));
        }
        self.files
            .retain(|file| file.root != InstallRoot::Game || keep_library(&file.destination));
        self.retain_mod_files(keep_library);
        self.validate()?;
        Ok(self)
    }

    fn retain_mod_files(&mut self, keep: impl Fn(&str) -> bool) {
        self.mod_files.retain(|_, paths| {
            paths.retain(|path| keep(path));
            !paths.is_empty()
        });
    }

    pub fn validate_xscal_coverage(&self) -> Result<()> {
        for file in &self.files {
            if file.root == InstallRoot::Game
                && (file.destination.eq_ignore_ascii_case("xscal.ini")
                    || file.destination.to_uppercase().starts_with("DATA/XSCAL/"))
            {
                ensure!(
                    self.xscal.iter().any(|bundle| bundle
                        .files
                        .iter()
                        .any(|path| path.eq_ignore_ascii_case(&file.destination))),
                    "xScal file requires compatibility metadata: {}",
                    file.destination
                );
            }
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(self.schema_version == 1, "unsupported pack manifest schema");
        ensure!(!self.pack_id.trim().is_empty(), "missing pack ID");
        ensure!(!self.version.trim().is_empty(), "missing pack version");
        plan_payloads(&self.files, &BTreeSet::new(), &BTreeMap::new())?;
        let game_files: BTreeSet<_> = self
            .files
            .iter()
            .filter(|file| file.root == InstallRoot::Game)
            .map(|file| file.destination.to_uppercase())
            .collect();
        for (name, paths) in &self.mod_files {
            ensure!(
                !name.trim().is_empty() && !paths.is_empty(),
                "invalid mod file ownership group"
            );
            let mut destinations = BTreeSet::new();
            for path in paths {
                let destination = path.to_uppercase();
                ensure!(
                    game_files.contains(&destination) && destinations.insert(destination),
                    "{name} must reference distinct existing game files: {path}"
                );
            }
        }
        for (name, paths) in &self.nsfw_mods {
            ensure!(
                !name.trim().is_empty() && !paths.is_empty(),
                "invalid NSFW mod group"
            );
            for path in paths {
                let path = path.to_uppercase();
                ensure!(
                    game_files.contains(&path),
                    "NSFW mod must reference an existing game file: {name}"
                );
            }
        }
        for bundle in &self.xscal {
            ensure!(
                !bundle.name.trim().is_empty()
                    && !bundle.tested_versions.trim().is_empty()
                    && !bundle.files.is_empty()
                    && !bundle.builds.is_empty(),
                "incomplete xScal bundle"
            );
            for path in &bundle.files {
                ensure!(
                    game_files.contains(&path.to_uppercase()),
                    "xScal bundle references a missing file: {path}"
                );
            }
            let mut versions = BTreeSet::new();
            for build in &bundle.builds {
                ensure!(
                    matches!(build.storefront.as_str(), "steam" | "xbox")
                        && build.executable_version.split('.').count() == 4
                        && build
                            .executable_version
                            .split('.')
                            .all(|part| part.parse::<u16>().is_ok())
                        && versions.insert((&build.storefront, &build.executable_version)),
                    "invalid or duplicate xScal build in {}",
                    bundle.name
                );
                ensure!(
                    build
                        .address_library
                        .to_uppercase()
                        .starts_with("DATA/XSCAL/ADDRESSLIBRARY/")
                        && bundle
                            .files
                            .iter()
                            .any(|file| file.eq_ignore_ascii_case(&build.address_library)),
                    "xScal library must be a file in the bundle's address-library directory"
                );
            }
        }
        let mut archives = BTreeSet::new();
        for name in self.archives.archive2.iter().chain(&self.archives.index) {
            ensure!(
                !name.contains([',', '/'])
                    && name.trim() == name
                    && name.to_ascii_lowercase().ends_with(".ba2")
                    && is_relative_path(name)
                    && game_files.contains(&format!("DATA/{}", name.to_uppercase())),
                "archive list entry has no matching Data file: {name}"
            );
            ensure!(
                archives.insert(name.to_uppercase()),
                "duplicate archive entry: {name}"
            );
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct PayloadPlan<'a> {
    pub upload: Vec<&'a PackFile>,
    pub reuse: Vec<&'a PackFile>,
    pub upload_bytes: u64,
}

/// Only objects verified through the Viewer link on an earlier run qualify for
/// reuse. Their current listing must also contain the expected path and size.
pub fn plan_payloads<'a>(
    files: &'a [PackFile],
    verified_hashes: &BTreeSet<String>,
    viewer_sizes: &BTreeMap<String, u64>,
) -> Result<PayloadPlan<'a>> {
    let mut destinations = BTreeSet::new();
    let mut payloads = BTreeMap::new();
    for file in files {
        ensure!(
            is_relative_path(&file.destination),
            "invalid pack destination: {}",
            file.destination
        );
        ensure!(
            is_sha256(&file.sha256) && file.sha256 == file.sha256.to_ascii_lowercase(),
            "invalid payload SHA-256"
        );
        ensure!(
            destinations.insert((file.root, file.destination.to_uppercase())),
            "duplicate pack destination: {}",
            file.destination
        );
        if let Some(previous) = payloads.insert(&file.sha256, file) {
            ensure!(
                previous.size_bytes == file.size_bytes,
                "conflicting sizes for payload {}",
                file.sha256
            );
        }
    }
    let mut plan = PayloadPlan {
        upload: Vec::new(),
        reuse: Vec::new(),
        upload_bytes: 0,
    };
    for file in payloads.into_values() {
        if verified_hashes.contains(&file.sha256)
            && viewer_sizes.get(&file.payload_path()) == Some(&file.size_bytes)
        {
            plan.reuse.push(file);
        } else {
            plan.upload_bytes = plan
                .upload_bytes
                .checked_add(file.size_bytes)
                .ok_or_else(|| anyhow::anyhow!("pack upload size overflow"))?;
            plan.upload.push(file);
        }
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_only_the_library_for_the_selected_storefront_and_build() -> Result<()> {
        let steam = "Data/XSCAL/AddressLibrary/steam.bin";
        let xbox = "Data/XSCAL/AddressLibrary/xbox.bin";
        let manifest = PackManifest {
            schema_version: 1,
            pack_id: "fixture".into(),
            version: "1".into(),
            archives: Default::default(),
            nsfw_mods: Default::default(),
            mod_files: BTreeMap::from([
                (
                    "First".into(),
                    ["dxgi.dll", steam, xbox].map(str::to_owned).to_vec(),
                ),
                ("Second".into(), vec!["dxgi.dll".into()]),
            ]),
            files: ["dxgi.dll", steam, xbox]
                .into_iter()
                .map(|destination| PackFile {
                    root: InstallRoot::Game,
                    destination: destination.into(),
                    sha256: "a".repeat(64),
                    size_bytes: 1,
                })
                .collect(),
            xscal: vec![XscalBundle {
                name: "xScal".into(),
                consumers: vec!["Test mod".into()],
                tested_versions: "test loader and plugin".into(),
                files: ["dxgi.dll", steam, xbox]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                builds: [("steam", steam), ("xbox", xbox)]
                    .into_iter()
                    .map(|(storefront, path)| XscalBuild {
                        storefront: storefront.into(),
                        executable_version: "1.2.3.4".into(),
                        address_library: path.into(),
                    })
                    .collect(),
            }],
        };
        manifest.validate_xscal_coverage()?;
        assert!(manifest.clone().resolve_xscal("xbox", "1.2.3.5").is_err());
        let selected = manifest.resolve_xscal("xbox", "1.2.3.4")?;
        assert_eq!(selected.mod_files["First"], ["dxgi.dll", xbox]);
        assert_eq!(selected.mod_files["Second"], ["dxgi.dll"]);
        assert_eq!(selected.xscal[0].builds.len(), 1);
        assert_eq!(selected.xscal[0].builds[0].address_library, xbox);
        assert_eq!(
            selected
                .files
                .iter()
                .map(|file| file.destination.as_str())
                .collect::<Vec<_>>(),
            ["dxgi.dll", xbox]
        );
        Ok(())
    }

    #[test]
    fn reuses_renamed_bytes_and_repairs_missing_shared_payload_once() -> Result<()> {
        let original = PackFile {
            root: InstallRoot::Game,
            destination: "Data/renamed.ba2".into(),
            sha256: "a".repeat(64),
            size_bytes: 100,
        };
        let files = [
            original.clone(),
            PackFile {
                destination: "Data/other.ba2".into(),
                ..original.clone()
            },
            PackFile {
                destination: "Data/mod.json".into(),
                sha256: "b".repeat(64),
                size_bytes: 17,
                ..original.clone()
            },
        ];
        let verified = BTreeSet::from([original.sha256.clone()]);
        let plan = plan_payloads(
            &files,
            &verified,
            &BTreeMap::from([(original.payload_path(), 100)]),
        )?;
        assert_eq!(plan.reuse.len(), 1);
        assert_eq!(plan.upload, [&files[2]]);
        assert_eq!(plan.upload_bytes, 17);

        let missing = plan_payloads(&files, &verified, &BTreeMap::new())?;
        assert_eq!(missing.upload.len(), 2);
        assert_eq!(missing.upload_bytes, 117);
        Ok(())
    }
}

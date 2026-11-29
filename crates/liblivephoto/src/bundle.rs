//! Versioned resource archives. Originals make resource-graph restoration exact.
//! Conversion outputs and sidecars are additional files, not substitutes for originals.
use crate::{
    AssetFormat, AssociatedResource, ComposedAsset, ConversionReport, Input, MediaTime,
    MotionAsset, MotionPhoto, MotionPhotoReadError as Error, ParseOptions, ResourceId,
    ResourceRelationship, ResourceRole, REPORT_SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, Error>;
pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub fn media_extension(mime: &str) -> &'static str {
    match mime {
        "image/jpeg" => "jpg",
        "image/heic" => "heic",
        "image/avif" => "avif",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        _ => "bin",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleFile {
    pub name: String,
    pub role: ResourceRole,
    pub mime: String,
    pub sidecar_for: Option<ResourceId>,
    #[serde(with = "crate::json::decimal_u64")]
    pub length: u64,
    pub sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BundleInput {
    SingleFile,
    ApplePair,
    Parts {
        presentation: Option<MediaTime>,
        auxiliary: Vec<BundlePart>,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundlePart {
    pub role: ResourceRole,
    pub mime: String,
    pub vendor_role: Option<String>,
    pub relationship: Option<ResourceRelationship>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleManifest {
    pub schema_version: u32,
    pub library_version: String,
    pub input: BundleInput,
    pub sources: Vec<BundleFile>,
    pub asset: MotionAsset,
    pub outputs: Vec<BundleFile>,
    pub conversion: Option<ConversionReport>,
}
#[derive(Debug, Clone, Copy)]
pub struct BundleLimits {
    pub max_manifest_bytes: usize,
    pub max_total_bytes: u64,
    pub max_files: usize,
}
impl Default for BundleLimits {
    fn default() -> Self {
        Self {
            max_manifest_bytes: 4 * 1024 * 1024,
            max_total_bytes: 1024 * 1024 * 1024,
            max_files: 8192,
        }
    }
}
#[derive(Debug)]
pub struct ResourceBundle {
    manifest: BundleManifest,
    files: BTreeMap<String, Vec<u8>>,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidContract(message.into())
}
pub(crate) fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        && !name.contains("..")
}
impl ResourceBundle {
    pub fn capture(photo: &MotionPhoto<'_>, output: Option<&ComposedAsset>) -> Result<Self> {
        photo.validate()?;
        let mut files = BTreeMap::new();
        let mut sources = Vec::new();
        for source in &photo.asset().sources {
            let bytes = photo
                .source_bytes(source.index)
                .ok_or(Error::InvalidResource)?;
            let resource = photo
                .resources()
                .find(|r| r.source_index == source.index)
                .ok_or(Error::InvalidResource)?;
            let mime = resource.mime.as_str();
            let name = format!("source-{}.{}", source.index, media_extension(mime));
            let role = resource.role;
            sources.push(BundleFile {
                name: name.clone(),
                role,
                mime: mime.into(),
                sidecar_for: None,
                length: bytes.len() as u64,
                sha256: sha256(bytes),
            });
            files.insert(name, bytes.to_vec());
        }
        let input = if photo.format() == AssetFormat::AppleLivePhoto {
            BundleInput::ApplePair
        } else if sources.len() == 1 {
            BundleInput::SingleFile
        } else {
            BundleInput::Parts {
                presentation: photo.presentation_time(),
                auxiliary: photo
                    .asset()
                    .sources
                    .iter()
                    .skip(2)
                    .map(|s| {
                        let r = photo
                            .resources()
                            .find(|r| r.source_index == s.index)
                            .ok_or(Error::InvalidResource)?;
                        Ok(BundlePart {
                            role: r.role,
                            mime: r.mime.clone(),
                            vendor_role: r.vendor_role.clone(),
                            relationship: r.relationship.clone(),
                        })
                    })
                    .collect::<Result<_>>()?,
            }
        };
        let mut outputs = Vec::new();
        if let Some(output) = output {
            for (index, file) in output.files.iter().enumerate() {
                let name = format!("output-{index}.{}", media_extension(&file.mime));
                outputs.push(BundleFile {
                    name: name.clone(),
                    role: file.role,
                    mime: file.mime.clone(),
                    sidecar_for: file.sidecar_for,
                    length: file.bytes.len() as u64,
                    sha256: sha256(&file.bytes),
                });
                files.insert(name, file.bytes.clone());
            }
        }
        Ok(Self {
            manifest: BundleManifest {
                schema_version: REPORT_SCHEMA_VERSION,
                library_version: env!("CARGO_PKG_VERSION").into(),
                input,
                sources,
                asset: photo.asset().clone(),
                outputs,
                conversion: output.map(|o| o.report.clone()),
            },
            files,
        })
    }
    pub fn manifest(&self) -> &BundleManifest {
        &self.manifest
    }
    pub fn manifest_json(&self) -> Result<Vec<u8>> {
        serde_json::to_vec_pretty(&self.manifest).map_err(|e| invalid(e.to_string()))
    }
    pub fn files(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.files.iter().map(|(k, v)| (k.as_str(), v.as_slice()))
    }
    /// The loader must honor the supplied maximum length before allocating.
    /// This API does no path resolution, networking or file publication itself.
    pub fn load(
        manifest: &[u8],
        limits: BundleLimits,
        mut loader: impl FnMut(&str, u64) -> Result<Vec<u8>>,
    ) -> Result<Self> {
        if manifest.len() > limits.max_manifest_bytes {
            return Err(Error::InputLimit);
        }
        let manifest: BundleManifest =
            serde_json::from_slice(manifest).map_err(|e| invalid(e.to_string()))?;
        if manifest.schema_version != REPORT_SCHEMA_VERSION {
            return Err(invalid("unsupported bundle schema version"));
        }
        if manifest.sources.len() + manifest.outputs.len() > limits.max_files {
            return Err(Error::InputLimit);
        }
        let expected = match &manifest.input {
            BundleInput::SingleFile => 1,
            BundleInput::ApplePair => 2,
            BundleInput::Parts { auxiliary, .. } => 2 + auxiliary.len(),
        };
        if manifest.sources.len() != expected {
            return Err(invalid("source count does not match input association"));
        }
        let mut seen = BTreeSet::new();
        let mut total = 0u64;
        for file in manifest.sources.iter().chain(&manifest.outputs) {
            if !safe_name(&file.name)
                || !seen.insert(&file.name)
                || file.sha256.len() != 64
                || !file.sha256.bytes().all(|c| c.is_ascii_hexdigit())
            {
                return Err(invalid("invalid or duplicate bundle file identity"));
            }
            total = total
                .checked_add(file.length)
                .filter(|v| *v <= limits.max_total_bytes)
                .ok_or(Error::InputLimit)?;
        }
        let mut files = BTreeMap::new();
        for file in manifest.sources.iter().chain(&manifest.outputs) {
            let bytes = loader(&file.name, file.length)?;
            if bytes.len() as u64 != file.length || sha256(&bytes) != file.sha256 {
                return Err(invalid(format!("length/hash mismatch: {}", file.name)));
            }
            files.insert(file.name.clone(), bytes);
        }
        let bundle = Self { manifest, files };
        bundle.parse(ParseOptions {
            max_input_bytes: usize::try_from(limits.max_total_bytes)
                .map_err(|_| Error::InputLimit)?,
            ..ParseOptions::forensic()
        })?;
        Ok(bundle)
    }
    /// Re-parse original sources and compare the derived graph. Serialized roles,
    /// offsets and provenance cannot silently override facts from source bytes.
    pub fn parse(&self, options: ParseOptions) -> Result<MotionPhoto<'_>> {
        let source = |i: usize| -> Result<&[u8]> {
            let record = self.manifest.sources.get(i).ok_or(Error::InvalidResource)?;
            self.files
                .get(&record.name)
                .map(Vec::as_slice)
                .ok_or(Error::InvalidResource)
        };
        let photo = match &self.manifest.input {
            BundleInput::SingleFile => MotionPhoto::parse(Input::SingleFile(source(0)?), options)?,
            BundleInput::ApplePair => MotionPhoto::parse(
                Input::ApplePair {
                    still: source(0)?,
                    movie: source(1)?,
                },
                options,
            )?,
            BundleInput::Parts {
                presentation,
                auxiliary,
            } => {
                let parts = auxiliary
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        Ok(AssociatedResource {
                            data: source(i + 2)?,
                            role: p.role,
                            mime: p.mime.clone(),
                            vendor_role: p.vendor_role.clone(),
                            relationship: p.relationship.clone(),
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                MotionPhoto::parse_resources(
                    source(0)?,
                    source(1)?,
                    *presentation,
                    &parts,
                    options,
                )?
            }
        };
        if photo.asset() != &self.manifest.asset {
            return Err(invalid("bundle graph differs from parsed sources"));
        }
        Ok(photo)
    }
}

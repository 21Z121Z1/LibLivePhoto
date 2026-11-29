//! Portable, self-reported consumer experiments. Creating a case proves no device behavior.
use crate::{sha256, ConversionOptions, MotionPhoto, MotionPhotoReadError as Error, TargetProfile};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDigest {
    pub name: String,
    #[serde(with = "crate::json::decimal_u64")]
    pub length: u64,
    pub sha256: String,
}
impl ArtifactDigest {
    pub fn new(name: impl Into<String>, bytes: &[u8]) -> Self {
        Self {
            name: name.into(),
            length: bytes.len() as u64,
            sha256: sha256(bytes),
        }
    }
    pub fn matches(&self, bytes: &[u8]) -> bool {
        self.length == bytes.len() as u64 && self.sha256 == sha256(bytes)
    }
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsumerEnvironment {
    pub device_model: Option<String>,
    pub os_version: Option<String>,
    pub gallery_name: Option<String>,
    pub gallery_version: Option<String>,
    pub camera_version: Option<String>,
    pub tested_at: Option<String>,
    pub import_method: Option<String>,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservationStatus {
    #[default]
    NotRun,
    Pass,
    Fail,
    NotApplicable,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsumerObservation {
    pub status: ObservationStatus,
    pub note: String,
    /// Relative names of hashed screenshots, logs or exported resources in evidence.
    pub evidence: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsumerCase {
    pub schema_version: u32,
    pub library_version: String,
    pub target: String,
    pub options: ConversionOptions,
    pub sources: Vec<ArtifactDigest>,
    pub outputs: Vec<ArtifactDigest>,
    pub environment: ConsumerEnvironment,
    pub checks: BTreeMap<String, ConsumerObservation>,
    pub evidence: Vec<ArtifactDigest>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsumerReview {
    pub complete: bool,
    pub failed: Vec<String>,
    pub missing: Vec<String>,
    pub evidence_scope: String,
}
const CHECKS: &[&str] = &[
    "recognition",
    "playback",
    "audio",
    "cover_selection",
    "edit_save",
    "export_resource_retention",
    "hdr",
    "portrait_bokeh",
];
impl ConsumerCase {
    pub fn new(
        photo: &MotionPhoto<'_>,
        target: TargetProfile,
        options: ConversionOptions,
        outputs: Vec<ArtifactDigest>,
    ) -> Self {
        Self::for_profile(
            photo,
            serde_json::to_value(target)
                .unwrap()
                .as_str()
                .unwrap()
                .into(),
            options,
            outputs,
        )
    }
    /// Named experimental profiles can use the same record and hash-checking tools.
    pub fn for_profile(
        photo: &MotionPhoto<'_>,
        target: String,
        options: ConversionOptions,
        outputs: Vec<ArtifactDigest>,
    ) -> Self {
        Self {
            schema_version: 1,
            library_version: env!("CARGO_PKG_VERSION").into(),
            target,
            options,
            sources: photo
                .asset()
                .sources
                .iter()
                .map(|s| {
                    ArtifactDigest::new(
                        format!("source-{}", s.index),
                        photo.source_bytes(s.index).unwrap_or_default(),
                    )
                })
                .collect(),
            outputs,
            environment: ConsumerEnvironment::default(),
            checks: CHECKS
                .iter()
                .map(|key| ((*key).into(), ConsumerObservation::default()))
                .collect(),
            evidence: Vec::new(),
        }
    }
    /// Check record completeness only. Digest verification is a separate caller operation.
    /// This does not change any writer's target_consumer support state.
    pub fn review(&self) -> Result<ConsumerReview, Error> {
        if self.schema_version != 1
            || self.target.trim().is_empty()
            || self.sources.is_empty()
            || self.outputs.is_empty()
        {
            return Err(Error::InvalidContract(
                "unsupported or empty consumer case".into(),
            ));
        }
        let mut seen = std::collections::BTreeSet::new();
        for a in self
            .sources
            .iter()
            .chain(&self.outputs)
            .chain(&self.evidence)
        {
            if !crate::bundle::safe_name(&a.name)
                || !seen.insert(&a.name)
                || a.sha256.len() != 64
                || !a.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(Error::InvalidContract(
                    "invalid case artifact identity".into(),
                ));
            }
        }
        let mut missing = Vec::new();
        for (name, value) in [
            ("device_model", &self.environment.device_model),
            ("os_version", &self.environment.os_version),
            ("gallery_name", &self.environment.gallery_name),
            ("gallery_version", &self.environment.gallery_version),
            ("tested_at", &self.environment.tested_at),
            ("import_method", &self.environment.import_method),
        ] {
            if value.as_ref().is_none_or(|s| s.trim().is_empty()) {
                missing.push(name.into());
            }
        }
        let mut failed = Vec::new();
        for key in CHECKS {
            let Some(c) = self.checks.get(*key) else {
                missing.push((*key).into());
                continue;
            };
            if c.status == ObservationStatus::NotRun || c.note.trim().is_empty() {
                missing.push((*key).into());
            }
            if c.status == ObservationStatus::Fail {
                failed.push((*key).into());
            }
            if matches!(c.status, ObservationStatus::Pass | ObservationStatus::Fail)
                && c.evidence.is_empty()
            {
                missing.push(format!("{key}.evidence"));
            }
            if c.evidence
                .iter()
                .any(|name| !self.evidence.iter().any(|a| a.name == *name))
            {
                return Err(Error::InvalidContract(format!(
                    "unknown evidence for {key}"
                )));
            }
        }
        Ok(ConsumerReview {
            complete: missing.is_empty(),
            failed,
            missing,
            evidence_scope:
                "self_reported_observations; artifacts require independent digest verification"
                    .into(),
        })
    }
}

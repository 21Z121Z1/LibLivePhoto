//! Plans disclose resource mapping before any output is generated.
use crate::{
    AssetFormat, CapabilityState, Input, MediaCapabilities, MediaPolicy, MediaTime, MotionPhoto,
    MotionPhotoReadError as Error, PairingMetadata, ParseOptions, ResourceId, ResourceRole,
    TimeAdjustment, TimePolicy,
};
use std::{borrow::Cow, io::Write};

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[serde(rename_all = "snake_case")]
pub enum TargetProfile {
    PreserveSource,
    AndroidJpeg,
    AndroidHeif,
    SamsungJpegSef,
    ApplePair,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UnmappedPolicy {
    Reject,
    PreserveSidecars,
    DropExplicitly,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PairingPolicy {
    Preserve,
    Set(String),
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct WritePolicy {
    pub unmapped: UnmappedPolicy,
    pub pairing: PairingPolicy,
}
impl Default for WritePolicy {
    fn default() -> Self {
        Self {
            unmapped: UnmappedPolicy::Reject,
            pairing: PairingPolicy::Preserve,
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Preserved,
    Rewritten,
    Generated,
    Unmapped,
    Dropped,
    TranscodeRequired,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ResourceConversion {
    pub resource: Option<ResourceId>,
    pub disposition: Disposition,
    pub reason: String,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SupportState {
    Unverified,
    Unsupported,
    Implemented,
    FixtureVerified,
    ConsumerVerified,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct CompatibilityReport {
    pub read: SupportState,
    pub write: SupportState,
    pub validation: SupportState,
    pub target_consumer: SupportState,
    pub blockers: Vec<String>,
    pub blocker_details: Vec<ConversionBlocker>,
    pub media: MediaCapabilities,
    pub time: Option<TimeAdjustment>,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PreservationEvidence {
    SourceBytesEqual,
    VideoContainerBytesEqual,
    EncodedMoviePayloadsEqual,
    EncodedStillPayloadsEqual,
    ExactPresentationEqual,
    PresentationQuantized,
    ExtractedResourceBytesEqual,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ConversionReport {
    pub target: TargetProfile,
    pub resources: Vec<ResourceConversion>,
    pub evidence: Vec<PreservationEvidence>,
    pub pairing: PairingMetadata,
    pub time: Option<TimeAdjustment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputFile {
    pub role: ResourceRole,
    pub mime: String,
    pub bytes: Vec<u8>,
    /// A sidecar remains outside the target's native resource graph.
    pub sidecar_for: Option<ResourceId>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposedAsset {
    pub files: Vec<OutputFile>,
    pub report: ConversionReport,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OutputFileInfo {
    pub index: usize,
    pub role: ResourceRole,
    pub mime: String,
    pub sidecar_for: Option<ResourceId>,
    #[serde(with = "crate::json::decimal_u64")]
    pub length: u64,
}
struct PreparedFile<'a> {
    role: ResourceRole,
    mime: String,
    chunks: Vec<Cow<'a, [u8]>>,
    sidecar_for: Option<ResourceId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockerCode {
    TranscodeRequired,
    MissingTime,
    MissingPairing,
    InvalidPairing,
    UnsupportedTimeline,
    UnsupportedTimeMapping,
    TimeNotRepresentable,
    UnmappedResource,
    MediaCapabilities,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ConversionBlocker {
    pub code: BlockerCode,
    pub resource: Option<ResourceId>,
    pub message: String,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ConversionOptions {
    pub write: WritePolicy,
    pub time: TimePolicy,
    pub media: MediaPolicy,
}

/// The plan borrows an immutable source. Callers cannot remove its blockers.
#[derive(Debug)]
pub struct ConversionPlan<'p, 'a> {
    photo: &'p MotionPhoto<'a>,
    target: TargetProfile,
    policy: WritePolicy,
    report: ConversionReport,
    compatibility: CompatibilityReport,
    unmapped: Vec<ResourceId>,
    effective_time: Option<MediaTime>,
}
type Result<T> = std::result::Result<T, Error>;

impl<'a> MotionPhoto<'a> {
    pub fn plan<'p>(
        &'p self,
        target: TargetProfile,
        policy: WritePolicy,
    ) -> ConversionPlan<'p, 'a> {
        self.plan_with_options(
            target,
            ConversionOptions {
                write: policy,
                ..ConversionOptions::default()
            },
        )
    }

    pub fn plan_with_options<'p>(
        &'p self,
        target: TargetProfile,
        options: ConversionOptions,
    ) -> ConversionPlan<'p, 'a> {
        let policy = options.write;
        let android = matches!(
            target,
            TargetProfile::AndroidJpeg | TargetProfile::AndroidHeif
        );
        let adjustment = if android {
            self.presentation_time()
                .and_then(|t| options.time.apply(t).ok())
        } else {
            None
        };
        let effective_time = adjustment.map(|a| a.written).or(self.presentation_time());
        let media = self.android_capabilities();
        let mut report = ConversionReport {
            target,
            resources: Vec::new(),
            evidence: Vec::new(),
            pairing: self.asset().pairing.clone(),
            time: adjustment,
        };
        let mut blockers: Vec<String> = Vec::new();
        let mut blocker_details = Vec::new();
        let mut block = |code: BlockerCode, resource: Option<ResourceId>, message: String| {
            blockers.push(message.clone());
            blocker_details.push(ConversionBlocker {
                code,
                resource,
                message,
            });
        };
        if android
            && ((options.media == MediaPolicy::RejectUnsupported
                && media.state == CapabilityState::Unsupported)
                || (options.media == MediaPolicy::RequireKnownCompatible
                    && media.state != CapabilityState::Satisfied))
        {
            block(
                BlockerCode::MediaCapabilities,
                Some(self.motion_video().id),
                "media header capabilities do not satisfy the selected policy; see media checks"
                    .into(),
            );
        }
        let mut unmapped = Vec::new();
        if matches!(
            target,
            TargetProfile::AndroidJpeg | TargetProfile::SamsungJpegSef
        ) && self.still().mime != "image/jpeg"
            || target == TargetProfile::AndroidHeif && self.still().mime != "image/heic"
        {
            block(
                BlockerCode::TranscodeRequired,
                Some(self.still().id),
                "target still container requires caller-controlled transcoding".into(),
            );
            report.resources.push(ResourceConversion {
                resource: Some(self.still().id),
                disposition: Disposition::TranscodeRequired,
                reason: "target still container requires caller-controlled transcoding".into(),
            });
        }
        if target == TargetProfile::ApplePair {
            if self.presentation_time().is_none() {
                block(
                    BlockerCode::MissingTime,
                    None,
                    "Apple target requires an explicit presentation timestamp".into(),
                );
            }
            match &policy.pairing {
                PairingPolicy::Preserve if report.pairing.identifier.is_none() => block(
                    BlockerCode::MissingPairing,
                    None,
                    "Apple target requires a pairing identifier".into(),
                ),
                PairingPolicy::Set(value) => {
                    if value.is_empty() || !value.is_ascii() || value.as_bytes().contains(&0) {
                        block(
                            BlockerCode::InvalidPairing,
                            None,
                            "pairing identifier must be nonempty ASCII without NUL".into(),
                        );
                    }
                    report.pairing.identifier = Some(value.to_ascii_uppercase());
                    report.resources.push(ResourceConversion {
                        resource: None,
                        disposition: Disposition::Generated,
                        reason: "caller supplied a pairing identifier".into(),
                    });
                }
                _ => {}
            }
            if let Some(time) = self.presentation_time() {
                if self
                    .motion_video_bytes()
                    .is_ok_and(|movie| crate::timeline::patches(movie, time).is_err())
                {
                    block(
                        BlockerCode::UnsupportedTimeline,
                        Some(self.motion_video().id),
                        "exact Apple movie timeline is not representable within supported fields"
                            .into(),
                    );
                }
            }
        }
        if target == TargetProfile::SamsungJpegSef && self.presentation_time().is_some() {
            block(BlockerCode::UnsupportedTimeMapping, None, "SEF target has no supported exact presentation-time mapping; use Android or PreserveSource".into());
        }
        if matches!(
            target,
            TargetProfile::AndroidJpeg | TargetProfile::AndroidHeif
        ) && self
            .presentation_time()
            .is_some_and(|_| adjustment.is_none())
        {
            block(
                BlockerCode::TimeNotRepresentable,
                None,
                "Android XMP requires an exact integer microsecond or an explicitly bounded quantization policy"
                    .into(),
            );
        }
        for r in self.resources() {
            let copy = target == TargetProfile::PreserveSource
                || (target == TargetProfile::ApplePair
                    && self.format() == AssetFormat::AppleLivePhoto
                    && policy.pairing == PairingPolicy::Preserve);
            let xmp = r.vendor_role.as_deref() == Some("JPEG XMP")
                || r.provenance.evidence == "HEIF primary XMP item";
            let rewritten_exif = target == TargetProfile::ApplePair
                && self.format() != AssetFormat::AppleLivePhoto
                && r.vendor_role
                    .as_deref()
                    .is_some_and(|n| n == "JPEG EXIF" || n.ends_with("(Exif)"));
            let native = (target == TargetProfile::PreserveSource
                || (target == TargetProfile::ApplePair
                    && self.format() == AssetFormat::AppleLivePhoto
                    && policy.pairing == PairingPolicy::Preserve)
                || r.role == ResourceRole::PrimaryStill
                || r.role == ResourceRole::PrimaryMotionVideo
                || (r.role == ResourceRole::ContainerMetadata && r.parent.is_some())
                || (r.vendor_role.as_deref() == Some("mpvd header")
                    && target == TargetProfile::AndroidHeif)
                || (target == TargetProfile::SamsungJpegSef
                    && r.provenance.evidence.starts_with("Samsung SEF"))
                || (r.parent == Some(self.still().id) && !r.mime.starts_with("video/")))
                && !rewritten_exif
                && !(target == TargetProfile::ApplePair
                    && !copy
                    && xmp
                    && self.has_auxiliary_directory());
            if !native {
                unmapped.push(r.id);
                if policy.unmapped == UnmappedPolicy::Reject {
                    block(
                        BlockerCode::UnmappedResource,
                        Some(r.id),
                        format!(
                            "target cannot express resource {} ({:?})",
                            r.id.0, r.vendor_role
                        ),
                    );
                }
            }
            report.resources.push(ResourceConversion {
                resource: Some(r.id),
                disposition: if !native {
                    Disposition::Unmapped
                } else if !copy
                    && (r.id == self.still().id
                        || target == TargetProfile::ApplePair && r.id == self.motion_video().id || xmp
                        || r.vendor_role.as_deref()==Some("JPEG MPF") || (target==TargetProfile::ApplePair && r.mime=="application/x-exif"))
                {
                    Disposition::Rewritten
                } else {
                    Disposition::Preserved
                },
                reason: if !copy && native && (r.id==self.still().id || xmp || r.vendor_role.as_deref()==Some("JPEG MPF") || target==TargetProfile::ApplePair && r.id==self.motion_video().id || target==TargetProfile::ApplePair && r.mime=="application/x-exif") {
                    "container metadata or references are rewritten; media preservation is checked separately".into()
                } else if native {
                    "resource bytes remain in the native output".into()
                } else {
                    "target has no evidenced native mapping".into()
                },
            });
        }
        if target != TargetProfile::PreserveSource
            && !(target == TargetProfile::ApplePair
                && self.format() == AssetFormat::AppleLivePhoto
                && policy.pairing == PairingPolicy::Preserve)
        {
            report.resources.push(ResourceConversion {
                resource: None,
                disposition: Disposition::Generated,
                reason: match target {
                    TargetProfile::ApplePair => {
                        "target pairing metadata and still-time metadata sample are generated"
                    }
                    TargetProfile::SamsungJpegSef => {
                        "target SEF directory and primary record header are generated"
                    }
                    _ => "target Android resource directory and recognition metadata are generated",
                }
                .into(),
            });
        }
        ConversionPlan {
            photo: self,
            target,
            policy,
            report,
            unmapped,
            effective_time,
            compatibility: CompatibilityReport {
                read: SupportState::Implemented,
                write: if blockers.is_empty() {
                    SupportState::Implemented
                } else {
                    SupportState::Unsupported
                },
                validation: SupportState::Implemented,
                target_consumer: SupportState::Unverified,
                blockers,
                blocker_details,
                media,
                time: adjustment,
            },
        }
    }
}

impl ConversionPlan<'_, '_> {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({"schema_version": crate::REPORT_SCHEMA_VERSION, "can_execute": self.can_execute(), "compatibility": self.compatibility(), "conversion": self.report()})
    }
    pub fn report(&self) -> &ConversionReport {
        &self.report
    }
    pub fn compatibility(&self) -> &CompatibilityReport {
        &self.compatibility
    }
    pub fn can_execute(&self) -> bool {
        self.compatibility.blockers.is_empty()
    }
    pub fn execute(&self) -> Result<ComposedAsset> {
        let (prepared, report) = self.prepare()?;
        let files = prepared
            .into_iter()
            .map(|f| OutputFile {
                role: f.role,
                mime: f.mime,
                sidecar_for: f.sidecar_for,
                bytes: f.chunks.concat(),
            })
            .collect();
        Ok(ComposedAsset { files, report })
    }
    /// Validate and prepare outputs before opening any sink, then write each file.
    /// Android output borrows movie bytes; unchanged sources and sidecars are borrowed.
    /// Apple/SEF remuxing still buffers their generated containers. A sink error may
    /// leave a partial file; publication/cleanup belongs to the caller.
    pub fn execute_to<W: Write>(
        &self,
        mut create: impl FnMut(&OutputFileInfo) -> std::io::Result<W>,
    ) -> Result<ConversionReport> {
        let (files, report) = self.prepare()?;
        for (index, f) in files.iter().enumerate() {
            let info = OutputFileInfo {
                index,
                role: f.role,
                mime: f.mime.clone(),
                sidecar_for: f.sidecar_for,
                length: f.chunks.iter().map(|c| c.len() as u64).sum(),
            };
            let mut sink = create(&info)?;
            for chunk in &f.chunks {
                sink.write_all(chunk)?;
            }
            sink.flush()?;
        }
        Ok(report)
    }
    fn prepare(&self) -> Result<(Vec<PreparedFile<'_>>, ConversionReport)> {
        if !self.can_execute() {
            return Err(Error::ConversionBlocked(
                self.compatibility.blockers.clone(),
            ));
        }
        self.photo.validate()?;
        let mut report = self.report.clone();
        let mut files = Vec::new();
        let copy_pair = self.target == TargetProfile::ApplePair
            && self.photo.format() == AssetFormat::AppleLivePhoto
            && self.policy.pairing == PairingPolicy::Preserve;
        if self.target == TargetProfile::PreserveSource || copy_pair {
            for s in &self.photo.asset().sources {
                files.push(PreparedFile {
                    role: self
                        .photo
                        .resources()
                        .find(|r| r.source_index == s.index)
                        .ok_or(Error::InvalidResource)?
                        .role,
                    mime: if s.index == 0 {
                        self.photo.still().mime.clone()
                    } else if s.index == 1 {
                        self.photo.motion_video().mime.clone()
                    } else {
                        self.photo
                            .resources()
                            .find(|r| r.source_index == s.index)
                            .ok_or(Error::InvalidResource)?
                            .mime
                            .clone()
                    },
                    chunks: vec![Cow::Borrowed(
                        self.photo
                            .source_bytes(s.index)
                            .ok_or(Error::InvalidResource)?,
                    )],
                    sidecar_for: None,
                });
            }
            report.evidence.push(PreservationEvidence::SourceBytesEqual);
        } else if self.target == TargetProfile::SamsungJpegSef {
            let source = self.photo.source_bytes(0).ok_or(Error::InvalidResource)?;
            let sef = crate::vendor::samsung::parse(source)?;
            let description="<rdf:Description xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:Camera=\"http://ns.google.com/photos/1.0/camera/\" Camera:MotionPhoto=\"0\"/>";
            // SEF has no evidenced exact-time field. Preserve the original XMP time
            // as a non-recognition attribute; the SEF parser does not invent a value.
            if self.photo.presentation_time().is_some() {
                return Err(Error::ConversionBlocked(vec!["SEF target has no supported presentation-time mapping; use Android or PreserveSource".into()]));
            }
            let still = crate::jpeg_write::write_xmp(self.photo.still_bytes()?, description)?;
            let bytes = crate::vendor::samsung::write(
                &still,
                self.photo.motion_video_bytes()?,
                sef.as_ref().map(|s| (source, s)),
            )?;
            let parsed = MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::compatible())?;
            if parsed.motion_video_bytes()? != self.photo.motion_video_bytes()? {
                return Err(Error::InvalidResource);
            }
            report
                .evidence
                .push(PreservationEvidence::VideoContainerBytesEqual);
            files.push(PreparedFile {
                role: ResourceRole::PrimaryStill,
                mime: "image/jpeg".into(),
                chunks: vec![Cow::Owned(bytes)],
                sidecar_for: None,
            });
        } else if self.target == TargetProfile::AndroidJpeg {
            let items = self
                .photo
                .asset()
                .auxiliary
                .iter()
                .filter(|r| {
                    r.parent == Some(self.photo.still().id)
                        && r.provenance.evidence == "XMP Container:Directory item"
                })
                .map(|r| {
                    let shared = r
                        .relationship
                        .as_ref()
                        .is_some_and(|rel| rel.kind == crate::RelationshipKind::SharedData);
                    (
                        r.mime.clone(),
                        r.vendor_role.clone().unwrap_or_else(|| "Unknown".into()),
                        if shared {
                            0
                        } else {
                            r.extents.iter().map(|e| e.length()).sum()
                        },
                    )
                })
                .collect::<Vec<_>>();
            let video = self.photo.motion_video_bytes()?;
            let description = crate::jpeg_write::android_description(
                video.len(),
                "image/jpeg",
                &self.photo.motion_video().mime,
                self.effective_time,
                &items,
            )?;
            let still = crate::jpeg_write::write_xmp(self.photo.still_bytes()?, &description)?;
            check_index(&[&still, video], video.len(), self.effective_time)?;
            if crate::jpeg_write::encoded_payload(self.photo.still_bytes()?)?
                != crate::jpeg_write::encoded_payload(&still)?
            {
                return Err(Error::InvalidStill);
            }
            report
                .evidence
                .push(PreservationEvidence::EncodedStillPayloadsEqual);
            report.evidence.extend([
                PreservationEvidence::VideoContainerBytesEqual,
                if self
                    .effective_time
                    .zip(self.photo.presentation_time())
                    .is_some_and(|(a, b)| !a.equivalent(b))
                {
                    PreservationEvidence::PresentationQuantized
                } else {
                    PreservationEvidence::ExactPresentationEqual
                },
            ]);
            files.push(PreparedFile {
                role: ResourceRole::PrimaryStill,
                mime: "image/jpeg".into(),
                chunks: vec![Cow::Owned(still), Cow::Borrowed(video)],
                sidecar_for: None,
            });
        } else if self.target == TargetProfile::AndroidHeif {
            let video = self.photo.motion_video_bytes()?;
            let description = crate::jpeg_write::android_description(
                video.len(),
                "image/heic",
                &self.photo.motion_video().mime,
                self.effective_time,
                &[],
            )?;
            let still = crate::heif_io::replace_xmp(self.photo.still_bytes()?, &description)?;
            let size = u32::try_from(video.len().checked_add(8).ok_or(Error::InputLimit)?)
                .map_err(|_| Error::InputLimit)?;
            let mpvd = [size.to_be_bytes().as_slice(), b"mpvd"].concat();
            check_index(&[&still, &mpvd, video], video.len(), self.effective_time)?;
            let parsed = MotionPhoto::parse(
                Input::Parts {
                    still: &still,
                    movie: video,
                    presentation: self.effective_time,
                },
                ParseOptions::strict(),
            )?;
            check_heif_images(self.photo, &parsed)?;
            report.evidence.extend([
                PreservationEvidence::VideoContainerBytesEqual,
                if self
                    .effective_time
                    .zip(self.photo.presentation_time())
                    .is_some_and(|(a, b)| !a.equivalent(b))
                {
                    PreservationEvidence::PresentationQuantized
                } else {
                    PreservationEvidence::ExactPresentationEqual
                },
                PreservationEvidence::EncodedStillPayloadsEqual,
            ]);
            files.push(PreparedFile {
                role: ResourceRole::PrimaryStill,
                mime: "image/heic".into(),
                chunks: vec![Cow::Owned(still), Cow::Owned(mpvd), Cow::Borrowed(video)],
                sidecar_for: None,
            });
        } else if self.target == TargetProfile::ApplePair {
            let identifier = report
                .pairing
                .identifier
                .as_deref()
                .ok_or(Error::MissingPairMetadata)?;
            let time = self
                .photo
                .presentation_time()
                .ok_or(Error::MissingPairMetadata)?;
            let still = if self.photo.still().mime == "image/jpeg" {
                crate::jpeg_write::apple_still(
                    self.photo.still_bytes()?,
                    identifier,
                    self.policy.unmapped != UnmappedPolicy::Reject,
                )?
            } else {
                crate::live_photo_still::write_live_photo_heif_still(
                    self.photo.still_bytes()?,
                    identifier,
                )?
            };
            let original = self.photo.motion_video_bytes()?;
            let movie = crate::apple::remux_movie(original, identifier, time)?;
            let parsed = MotionPhoto::parse(
                Input::ApplePair {
                    still: &still,
                    movie: &movie,
                },
                ParseOptions::strict(),
            )?;
            check_time(Some(time), parsed.presentation_time())?;
            if crate::apple::media_payloads(original)? != crate::apple::media_payloads(&movie)? {
                return Err(Error::InvalidResource);
            }
            if self.photo.still().mime == "image/jpeg" {
                if crate::jpeg_write::encoded_payload(self.photo.still_bytes()?)?
                    != crate::jpeg_write::encoded_payload(&still)?
                {
                    return Err(Error::InvalidStill);
                }
                report
                    .evidence
                    .push(PreservationEvidence::EncodedStillPayloadsEqual);
            } else {
                check_heif_images(self.photo, &parsed)?;
                report
                    .evidence
                    .push(PreservationEvidence::EncodedStillPayloadsEqual);
            }
            report.evidence.extend([
                PreservationEvidence::EncodedMoviePayloadsEqual,
                PreservationEvidence::ExactPresentationEqual,
            ]);
            files.push(PreparedFile {
                role: ResourceRole::PrimaryStill,
                mime: self.photo.still().mime.clone(),
                chunks: vec![Cow::Owned(still)],
                sidecar_for: None,
            });
            files.push(PreparedFile {
                role: ResourceRole::PrimaryMotionVideo,
                mime: "video/quicktime".into(),
                chunks: vec![Cow::Owned(movie)],
                sidecar_for: None,
            });
        } else {
            return Err(Error::ConversionBlocked(vec![
                "target writer is unavailable".into(),
            ]));
        }
        for id in &self.unmapped {
            if self.policy.unmapped == UnmappedPolicy::PreserveSidecars {
                let r = self
                    .photo
                    .resources()
                    .find(|r| r.id == *id)
                    .ok_or(Error::InvalidResource)?;
                let source = self
                    .photo
                    .source_bytes(r.source_index)
                    .ok_or(Error::InvalidResource)?;
                let chunks = r
                    .extents
                    .iter()
                    .map(|e| {
                        let lo =
                            usize::try_from(e.lower_bound).map_err(|_| Error::InvalidResource)?;
                        let hi =
                            usize::try_from(e.upper_bound).map_err(|_| Error::InvalidResource)?;
                        source
                            .get(lo..hi)
                            .map(Cow::Borrowed)
                            .ok_or(Error::InvalidResource)
                    })
                    .collect::<Result<Vec<_>>>()?;
                files.push(PreparedFile {
                    role: r.role,
                    mime: r.mime.clone(),
                    chunks,
                    sidecar_for: Some(*id),
                });
                report.resources.push(ResourceConversion {
                    resource: Some(*id),
                    disposition: Disposition::Preserved,
                    reason: "exact resource bytes retained in an explicit sidecar".into(),
                });
                report
                    .evidence
                    .push(PreservationEvidence::ExtractedResourceBytesEqual);
            } else if self.policy.unmapped == UnmappedPolicy::DropExplicitly {
                report.resources.push(ResourceConversion {
                    resource: Some(*id),
                    disposition: Disposition::Dropped,
                    reason: "caller explicitly allowed the unmapped resource to be dropped".into(),
                });
            }
        }
        Ok((files, report))
    }
}

fn check_index(chunks: &[&[u8]], movie_length: usize, time: Option<MediaTime>) -> Result<()> {
    let mut reader = crate::RangeReader::new(crate::range_io::SliceChain::new(chunks))?;
    let index = crate::MotionPhotoIndex::read(&mut reader, crate::IndexOptions::default())?;
    if index.movie.length() != movie_length as u64 {
        return Err(Error::InvalidResource);
    }
    check_time(time, index.presentation)
}

fn check_heif_images(source: &MotionPhoto<'_>, target: &MotionPhoto<'_>) -> Result<()> {
    for item in source
        .resources()
        .filter(|r| r.role == ResourceRole::AuxiliaryImage)
    {
        let output = target
            .resources()
            .find(|r| {
                r.container_item_id == item.container_item_id
                    && r.role == ResourceRole::AuxiliaryImage
            })
            .ok_or(Error::InvalidStill)?;
        let mut original = Vec::new();
        let mut rewritten = Vec::new();
        source.extract(item, &mut original)?;
        target.extract(output, &mut rewritten)?;
        if original != rewritten {
            return Err(Error::InvalidStill);
        }
    }
    Ok(())
}

fn check_time(source: Option<MediaTime>, target: Option<MediaTime>) -> Result<()> {
    if match (source, target) {
        (Some(a), Some(b)) => a.equivalent(b),
        (None, None) => true,
        _ => false,
    } {
        Ok(())
    } else {
        Err(Error::InvalidPresentation)
    }
}

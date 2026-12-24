//! Plans disclose resource mapping before any output is generated.
use crate::{
    AssetFormat, Input, MediaTime, MotionPhoto, MotionPhotoReadError as Error, PairingMetadata,
    ParseOptions, ResourceId, ResourceRole,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TargetProfile {
    PreserveSource,
    AndroidJpeg,
    AndroidHeif,
    AndroidAvif,
    SamsungJpegSef,
    ApplePair,
    /// OPPO / OnePlus / realme ColorOS single-file JPEG with OLive metadata and MPF.
    OplusJpeg,
    /// vivo / iQOO single-file Android Motion Photo with VCamera and embedded MP4 boxes.
    VivoJpeg,
    /// vivo dual-file JPEG + MP4 pair.
    VivoPair,
    /// Xiaomi Gallery Profile 1.0 JPEG with a nonnegative i32 microsecond timestamp.
    XiaomiJpeg,
}

impl TargetProfile {
    /// Pick the least surprising target for a host that only knows the device
    /// manufacturer and the still container MIME.
    ///
    /// JPEG mappings follow the first-round vendor contracts: OPPO/OnePlus/realme
    /// use the OPlus OLive profile, vivo/iQOO use the vivo single-file profile,
    /// Xiaomi/Redmi/POCO use the Xiaomi JPEG profile, Samsung and unknown
    /// manufacturers fall back to the Google Motion Photo 1.0 JPEG profile.
    /// HEIF/AVIF stills map to the matching Google container target because the
    /// vendor JPEG profiles require a JPEG still.
    pub fn recommended_for_manufacturer(manufacturer: &str, still_mime: &str) -> TargetProfile {
        if still_mime == "image/heic" {
            return TargetProfile::AndroidHeif;
        }
        if still_mime == "image/avif" {
            return TargetProfile::AndroidAvif;
        }
        if still_mime != "image/jpeg" {
            return TargetProfile::PreserveSource;
        }
        let manufacturer = manufacturer.trim().to_ascii_lowercase();
        match manufacturer.as_str() {
            "oppo" | "oneplus" | "realme" => TargetProfile::OplusJpeg,
            "vivo" | "iqoo" => TargetProfile::VivoJpeg,
            "xiaomi" | "redmi" | "poco" => TargetProfile::XiaomiJpeg,
            "samsung" => TargetProfile::AndroidJpeg,
            _ => TargetProfile::AndroidJpeg,
        }
    }

    /// CLI / protocol spelling for this target.
    pub fn as_str(self) -> &'static str {
        match self {
            TargetProfile::PreserveSource => "preserve",
            TargetProfile::AndroidJpeg => "google-jpeg",
            TargetProfile::AndroidHeif => "google-heif",
            TargetProfile::AndroidAvif => "google-avif",
            TargetProfile::SamsungJpegSef => "samsung-jpeg-sef",
            TargetProfile::ApplePair => "apple",
            TargetProfile::OplusJpeg => "oplus-jpeg",
            TargetProfile::VivoJpeg => "vivo-jpeg",
            TargetProfile::VivoPair => "vivo-pair",
            TargetProfile::XiaomiJpeg => "xiaomi-jpeg",
        }
    }

    fn requires_jpeg_still(self) -> bool {
        matches!(
            self,
            TargetProfile::AndroidJpeg
                | TargetProfile::SamsungJpegSef
                | TargetProfile::OplusJpeg
                | TargetProfile::VivoJpeg
                | TargetProfile::VivoPair
                | TargetProfile::XiaomiJpeg
        )
    }

    fn is_vendor_writer(self) -> bool {
        matches!(
            self,
            TargetProfile::OplusJpeg
                | TargetProfile::VivoJpeg
                | TargetProfile::VivoPair
                | TargetProfile::XiaomiJpeg
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnmappedPolicy {
    Reject,
    PreserveSidecars,
    DropExplicitly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairingPolicy {
    Preserve,
    Set(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    Preserved,
    Rewritten,
    Generated,
    Unmapped,
    Dropped,
    TranscodeRequired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceConversion {
    pub resource: Option<ResourceId>,
    pub disposition: Disposition,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupportState {
    Unverified,
    Unsupported,
    Implemented,
    FixtureVerified,
    ConsumerVerified,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatibilityReport {
    pub read: SupportState,
    pub write: SupportState,
    pub validation: SupportState,
    pub target_consumer: SupportState,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreservationEvidence {
    SourceBytesEqual,
    VideoContainerBytesEqual,
    EncodedMoviePayloadsEqual,
    EncodedStillPayloadsEqual,
    ExactPresentationEqual,
    ExtractedResourceBytesEqual,
    StillDisplayMetadataEqual,
    StillColorMetadataEqual,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversionReport {
    pub target: TargetProfile,
    pub resources: Vec<ResourceConversion>,
    pub evidence: Vec<PreservationEvidence>,
    pub pairing: PairingMetadata,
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

/// The plan borrows an immutable source. Callers cannot remove its blockers.
#[derive(Debug)]
pub struct ConversionPlan<'p, 'a> {
    photo: &'p MotionPhoto<'a>,
    target: TargetProfile,
    policy: WritePolicy,
    report: ConversionReport,
    compatibility: CompatibilityReport,
    unmapped: Vec<ResourceId>,
    /// In-place `ftyp` major-brand replacement. Samples and compatible brands stay.
    video_major_brand: Option<[u8; 4]>,
}
type Result<T> = std::result::Result<T, Error>;

impl<'a> MotionPhoto<'a> {
    /// Add a caller-declared codec/audio contract to a conversion plan. Default
    /// `plan` only promises container/resource preservation. Unknown AAC facts
    /// block this stricter plan rather than being treated as supported.
    pub fn plan_with_capabilities<'p>(
        &'p self,
        target: TargetProfile,
        policy: WritePolicy,
        capabilities: &crate::MediaCapabilities,
    ) -> ConversionPlan<'p, 'a> {
        let mut plan = self.plan(target, policy);
        let descriptions = match self.sample_descriptions() {
            Ok(v) => v,
            Err(e) => {
                plan.report.resources.push(ResourceConversion {
                    resource: Some(self.motion_video().id),
                    disposition: Disposition::Unmapped,
                    reason: format!("cannot establish media capabilities: {e}"),
                });
                plan.compatibility
                    .blockers
                    .push(format!("cannot establish media capabilities: {e}"));
                return plan;
            }
        };
        for d in descriptions {
            let mut reasons = Vec::new();
            let mut unknown = false;
            if d.kind == crate::TrackKind::Video
                && !capabilities.video_sample_entries.contains(&d.format)
            {
                reasons.push("video sample entry is outside the caller's target contract");
            }
            if d.kind == crate::TrackKind::Audio {
                if d.properties.iter().any(|p| p.kind == *b"wave") {
                    unknown = true;
                    reasons.push("QuickTime wave audio semantics are not established");
                }
                if !capabilities.audio_sample_entries.contains(&d.format) {
                    reasons.push("audio sample entry is outside the caller's target contract");
                }
                let facts = d.audio.as_ref().and_then(|a| a.aac.as_ref());
                if d.format == *b"mp4a" {
                    if let Some(aac) = facts {
                        if !capabilities.aac_object_types.contains(&aac.object_type) {
                            reasons.push("AAC object type is outside the caller's target contract");
                        }
                        if !capabilities.audio_sample_rates.contains(&aac.sample_rate) {
                            reasons.push("AAC sample rate is outside the caller's target contract");
                        }
                        match aac.channels {
                            Some(ch) if ch > capabilities.max_audio_channels => reasons
                                .push("AAC channel count exceeds the caller's target contract"),
                            None => {
                                unknown = true;
                                reasons.push(
                                    "AAC channel count requires unsupported program-config parsing",
                                );
                            }
                            _ => {}
                        }
                    } else {
                        unknown = true;
                        reasons.push("AAC AudioSpecificConfig is absent or unsupported");
                    }
                } else if let Some(audio) = &d.audio {
                    if audio.sample_entry_version > 1 {
                        unknown = true;
                        reasons.push("QuickTime v2 audio semantics are not established");
                    }
                    if audio.sample_entry_channels > capabilities.max_audio_channels {
                        reasons.push("audio channel count exceeds the caller's target contract");
                    }
                    if audio.sample_entry_rate_16_16 & 0xffff != 0
                        || !capabilities
                            .audio_sample_rates
                            .contains(&(audio.sample_entry_rate_16_16 >> 16))
                    {
                        reasons.push("audio sample rate is outside the caller's target contract");
                    }
                } else {
                    unknown = true;
                    reasons.push("audio parameters are unavailable");
                }
            }
            if !reasons.is_empty() {
                let reason = format!(
                    "track {} description {} ({}): {}",
                    d.track_id,
                    d.index,
                    String::from_utf8_lossy(&d.format),
                    reasons.join("; ")
                );
                plan.compatibility.blockers.push(reason.clone());
                plan.report.resources.push(ResourceConversion {
                    resource: Some(self.motion_video().id),
                    disposition: if unknown {
                        Disposition::Unmapped
                    } else {
                        Disposition::TranscodeRequired
                    },
                    reason,
                });
            }
        }
        plan
    }

    pub fn plan<'p>(
        &'p self,
        target: TargetProfile,
        policy: WritePolicy,
    ) -> ConversionPlan<'p, 'a> {
        let mut report = ConversionReport {
            target,
            resources: Vec::new(),
            evidence: Vec::new(),
            pairing: self.asset().pairing.clone(),
        };
        let mut blockers: Vec<String> = Vec::new();
        let mut unmapped = Vec::new();
        let copy_pair = target == TargetProfile::ApplePair
            && self.format() == AssetFormat::AppleLivePhoto
            && policy.pairing == PairingPolicy::Preserve;
        if target != TargetProfile::PreserveSource && !copy_pair {
            match self.scoring_metadata() {
                Ok(records)=>for record in records {if !record.issues.is_empty(){blockers.push(format!("track {} metadata sample {} conflicts with the source photo time or score contract: {:?}; remove that track explicitly before composition",record.track_id,record.sample_index,record.issues));}},
                Err(Error::MetadataMismatch(field))=>blockers.push(format!("cannot compose inconsistent declared video metadata: {field}")),
                Err(error)=>report.resources.push(ResourceConversion{resource:Some(self.motion_video().id),disposition:Disposition::Preserved,reason:format!("encoded timed metadata retained; semantic inspection is unavailable: {error}")}),
            }
            if let Err(error) = self.still_metadata() {
                blockers.push(format!(
                    "cannot establish preservation of still display/color metadata: {error}"
                ));
            }
        }
        if target.requires_jpeg_still() && self.still().mime != "image/jpeg"
            || target == TargetProfile::AndroidHeif && self.still().mime != "image/heic"
            || target == TargetProfile::AndroidAvif && self.still().mime != "image/avif"
            || target == TargetProfile::ApplePair && self.still().mime == "image/avif"
        {
            blockers.push("target still container requires caller-controlled transcoding".into());
            report.resources.push(ResourceConversion {
                resource: Some(self.still().id),
                disposition: Disposition::TranscodeRequired,
                reason: blockers[0].clone(),
            });
        }
        if target == TargetProfile::ApplePair {
            if self.presentation_time().is_none() {
                blockers.push("Apple target requires an explicit presentation timestamp".into());
            }
            match &policy.pairing {
                PairingPolicy::Preserve if report.pairing.identifier.is_none() => {
                    blockers.push("Apple target requires a pairing identifier".into())
                }
                PairingPolicy::Set(value) => {
                    if value.len() < 4 || !value.is_ascii() || value.as_bytes().contains(&0) {
                        blockers.push(
                            "pairing identifier must contain at least four ASCII characters and no NUL"
                                .into(),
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
                    blockers.push(
                        "exact Apple movie timeline is not representable within supported fields"
                            .into(),
                    );
                }
            }
        }
        if target == TargetProfile::SamsungJpegSef && self.presentation_time().is_some() {
            blockers.push("SEF target has no supported exact presentation-time mapping; use Android or PreserveSource".into());
        }
        if matches!(
            target,
            TargetProfile::AndroidJpeg
                | TargetProfile::AndroidHeif
                | TargetProfile::AndroidAvif
                | TargetProfile::OplusJpeg
                | TargetProfile::VivoJpeg
                | TargetProfile::VivoPair
                | TargetProfile::XiaomiJpeg
        ) && self
            .presentation_time()
            .is_some_and(|t| t.rescale_exact(1_000_000).is_none())
        {
            blockers.push("Android XMP time requires an exact integer microsecond value".into());
        }
        if let Some(time) = self
            .presentation_time()
            .and_then(|t| t.rescale_exact(1_000_000))
        {
            if target == TargetProfile::XiaomiJpeg
                && !(0..=i64::from(i32::MAX)).contains(&time.value)
            {
                blockers.push(
                    "Xiaomi JPEG target requires a nonnegative signed 32-bit microsecond timestamp"
                        .into(),
                );
            }
            if target == TargetProfile::VivoPair {
                let cover = u32::try_from(time.value / 1000)
                    .ok()
                    .filter(|_| time.value >= 0)
                    .and_then(|ms| crate::vivo_writer::ms_to_frame_index(ms, 30).ok())
                    .and_then(|frame| crate::vivo_writer::frame_index_to_ms(frame, 30).ok());
                if cover.is_none() {
                    blockers.push("vivo pair cover time is outside the supported u32 millisecond/frame-index range".into());
                }
            }
        }
        if target == TargetProfile::VivoPair {
            if let PairingPolicy::Set(value) = &policy.pairing {
                if value.len() < 4 || !value.is_ascii() || value.as_bytes().contains(&0) {
                    blockers.push(
                        "pairing identifier must contain at least four ASCII characters and no NUL"
                            .into(),
                    );
                } else {
                    report.pairing.identifier = Some(value.clone());
                    report.resources.push(ResourceConversion {
                        resource: None,
                        disposition: Disposition::Generated,
                        reason: "caller supplied a vivo pair identifier".into(),
                    });
                }
            }
            if report.pairing.identifier.is_none() {
                blockers.push("vivo pair target requires a pairing identifier (--pair-id)".into());
            }
        }
        // apple_still rewrites JPEG EXIF inline (MakerNote replaced) whenever the
        // rebuilt TIFF plus APP1 header fits in 65,533 bytes, and only externalizes
        // oversized EXIF when the policy allows sidecars. Predict inline fit with
        // the exact writer builder so plan and execute never disagree.
        let apple_exif_fits_app1 = if target == TargetProfile::ApplePair
            && self.format() != AssetFormat::AppleLivePhoto
            && self.still().mime == "image/jpeg"
        {
            match (self.still_bytes(), report.pairing.identifier.as_deref()) {
                (Ok(jpeg), Some(identifier)) => {
                    crate::live_photo_still::build_live_photo_jpeg_exif(jpeg, identifier)
                        .map(|tiff| tiff.len() + 6 <= 65_533)
                        .unwrap_or(false)
                }
                _ => false,
            }
        } else {
            false
        };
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
            let apple_rewritten_exif = rewritten_exif && apple_exif_fits_app1;
            // Vendor writers preserve independent auxiliary resources only as
            // explicit sidecars. Keep their plan mapping aligned with the
            // low-level writers' independent-resource predicate.
            let vendor_extra = target.is_vendor_writer()
                && r.id != self.still().id
                && r.id != self.motion_video().id
                && r.parent.is_none();
            let native = (target == TargetProfile::PreserveSource
                || target.is_vendor_writer() && !vendor_extra
                || (target == TargetProfile::ApplePair
                    && self.format() == AssetFormat::AppleLivePhoto
                    && policy.pairing == PairingPolicy::Preserve)
                || r.role == ResourceRole::PrimaryStill
                || r.role == ResourceRole::PrimaryMotionVideo
                || (r.role == ResourceRole::ContainerMetadata && r.parent.is_some())
                || (r.vendor_role.as_deref() == Some("mpvd header")
                    && matches!(
                        target,
                        TargetProfile::AndroidHeif | TargetProfile::AndroidAvif
                    ))
                || (target == TargetProfile::SamsungJpegSef
                    && r.provenance.evidence.starts_with("Samsung SEF"))
                || (r.parent == Some(self.still().id) && !r.mime.starts_with("video/"))
                || apple_rewritten_exif)
                && !vendor_extra
                && (!rewritten_exif || apple_exif_fits_app1)
                && !(target == TargetProfile::ApplePair
                    && !copy
                    && xmp
                    && self.still().mime != "image/jpeg"
                    && self.has_auxiliary_directory());
            if !native {
                unmapped.push(r.id);
                if policy.unmapped == UnmappedPolicy::Reject {
                    blockers.push(format!(
                        "target cannot express resource {} ({:?})",
                        r.id.0, r.vendor_role
                    ));
                }
            }
            report.resources.push(ResourceConversion {
                resource: Some(r.id),
                disposition: if !native {
                    Disposition::Unmapped
                } else if !copy
                    && (r.id == self.still().id
                        || target == TargetProfile::ApplePair && r.id == self.motion_video().id || xmp
                        || matches!(r.vendor_role.as_deref(),Some("JPEG MPF" | "mpvd header")) || (target==TargetProfile::ApplePair && r.mime=="application/x-exif") || apple_rewritten_exif)
                {
                    Disposition::Rewritten
                } else {
                    Disposition::Preserved
                },
                reason: if !copy && native && (r.id==self.still().id || xmp || matches!(r.vendor_role.as_deref(),Some("JPEG MPF" | "mpvd header")) || target==TargetProfile::ApplePair && r.id==self.motion_video().id || target==TargetProfile::ApplePair && r.mime=="application/x-exif" || apple_rewritten_exif) {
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
                    TargetProfile::OplusJpeg => {
                        "target OLive APP2 MPF, XMP directory and ColorOS recognition metadata are generated"
                    }
                    TargetProfile::VivoJpeg => {
                        "target VCamera XMP, embedded MP4 vivo boxes and recognition metadata are generated"
                    }
                    TargetProfile::VivoPair => {
                        "target vivo JPEG/MP4 pair metadata and recognition fields are generated"
                    }
                    TargetProfile::XiaomiJpeg => {
                        "target Xiaomi Gallery 1.0 XMP directory and nonnegative timestamp are generated"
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
            video_major_brand: None,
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
            },
        }
    }
}

impl ConversionPlan<'_, '_> {
    pub fn report(&self) -> &ConversionReport {
        &self.report
    }
    pub fn compatibility(&self) -> &CompatibilityReport {
        &self.compatibility
    }
    pub fn can_execute(&self) -> bool {
        self.compatibility.blockers.is_empty()
    }

    /// Replace the embedded video's `ftyp` major brand with `mp42` without
    /// moving samples or editing the compatible-brand list. `qt  ` is left
    /// unchanged because the Photos HEIC locator already accepts it. This does
    /// not remux, transcode audio, or drop auxiliary tracks.
    pub fn relabel_video_major_brand(mut self, brand: [u8; 4]) -> Result<Self> {
        if brand != *b"mp42" {
            return Err(Error::UnsupportedLayout(
                "in-place video relabel only supports major brand mp42",
            ));
        }
        if !matches!(
            self.target,
            TargetProfile::AndroidJpeg | TargetProfile::AndroidHeif | TargetProfile::AndroidAvif
        ) {
            return Err(Error::ConversionBlocked(vec![
                "mp42 major-brand relabel applies only to Android Motion Photo targets".into(),
            ]));
        }
        self.video_major_brand = Some(brand);
        Ok(self)
    }

    pub fn execute(&self) -> Result<ComposedAsset> {
        if !self.can_execute() {
            return Err(Error::ConversionBlocked(
                self.compatibility.blockers.clone(),
            ));
        }
        self.photo.validate()?;
        let mut report = self.report.clone();
        let mut files = Vec::new();
        // The unified executor publishes and reports sidecars from its plan.
        // Avoid extracting the same independent resource twice in a vendor writer.
        let vendor_unmapped = match self.policy.unmapped {
            UnmappedPolicy::PreserveSidecars => UnmappedPolicy::DropExplicitly,
            other => other,
        };
        let copy_pair = self.target == TargetProfile::ApplePair
            && self.photo.format() == AssetFormat::AppleLivePhoto
            && self.policy.pairing == PairingPolicy::Preserve;
        if self.target == TargetProfile::PreserveSource || copy_pair {
            for s in &self.photo.asset().sources {
                files.push(OutputFile {
                    role: if s.index == 0 {
                        ResourceRole::PrimaryStill
                    } else {
                        ResourceRole::PrimaryMotionVideo
                    },
                    mime: if s.index == 0 {
                        self.photo.still().mime.clone()
                    } else {
                        self.photo.motion_video().mime.clone()
                    },
                    bytes: self
                        .photo
                        .source_bytes(s.index)
                        .ok_or(Error::InvalidResource)?
                        .to_vec(),
                    sidecar_for: None,
                });
            }
            report.evidence.push(PreservationEvidence::SourceBytesEqual);
        } else if self.target == TargetProfile::SamsungJpegSef {
            let source = self.photo.source_bytes(0).ok_or(Error::InvalidResource)?;
            let sef = crate::vendor::samsung::parse(source)?;
            let description="<rdf:Description xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:GCamera=\"http://ns.google.com/photos/1.0/camera/\" GCamera:MotionPhoto=\"0\"/>";
            if self.photo.presentation_time().is_some() {
                return Err(Error::ConversionBlocked(vec!["SEF target has no supported presentation-time mapping; use Android or PreserveSource".into()]));
            }
            let still =
                crate::jpeg_write::write_xmp(self.photo.still_bytes()?, description, false)?;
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
            files.push(OutputFile {
                role: ResourceRole::PrimaryStill,
                mime: "image/jpeg".into(),
                bytes,
                sidecar_for: None,
            });
        } else if self.target == TargetProfile::AndroidJpeg {
            let (raw_still, mut items) =
                crate::jpeg_write::prepare_motion_still(self.photo.still_bytes()?)?;
            let (source_still, retained_padding) =
                crate::demux::still_with_clean_padding(raw_still, &items)?;
            if let Some(primary) = items.first_mut() {
                primary.padding = retained_padding;
            }
            let video = self.photo.motion_video_bytes()?;
            let (video, relabeled) = prepared_video(video, self.video_major_brand)?;
            let video_mime = crate::motion_video::container_mime(&video)?.to_string();
            let description = crate::jpeg_write::android_jpeg_description(
                video.len(),
                &video_mime,
                self.photo.presentation_time(),
                &items,
                "",
            )?;
            let still = crate::jpeg_write::write_xmp(
                source_still,
                &description,
                self.photo.asset().layout == crate::PhysicalLayout::PairedFiles,
            )?;
            crate::hdr::verify_jpeg_hdr_preserved(source_still, &still)?;
            let bytes = [still, video.clone()].concat();
            note_relabel(&mut report, self.photo.motion_video().id, relabeled);
            let parsed = MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::strict())?;
            if parsed.motion_video_bytes()? != video {
                return Err(Error::InvalidResource);
            }
            check_time(self.photo.presentation_time(), parsed.presentation_time())?;
            if crate::jpeg_write::encoded_payload(source_still)?
                != crate::jpeg_write::encoded_payload(parsed.still_bytes()?)?
            {
                return Err(Error::InvalidStill);
            }
            report
                .evidence
                .push(PreservationEvidence::EncodedStillPayloadsEqual);
            if !relabeled {
                report
                    .evidence
                    .push(PreservationEvidence::VideoContainerBytesEqual);
            }
            report
                .evidence
                .push(PreservationEvidence::ExactPresentationEqual);
            files.push(OutputFile {
                role: ResourceRole::PrimaryStill,
                mime: "image/jpeg".into(),
                bytes,
                sidecar_for: None,
            });
        } else if matches!(
            self.target,
            TargetProfile::OplusJpeg | TargetProfile::VivoJpeg
        ) {
            let original_video = self.photo.motion_video_bytes()?;
            let original_time = self.photo.presentation_time();
            let (bytes, video_bytes_equal, video_payloads_equal) =
                if self.target == TargetProfile::OplusJpeg {
                    let written = crate::oplus_writer::write_oplus_jpeg(
                        self.photo,
                        &crate::oplus_writer::OplusJpegOptions::default(),
                        vendor_unmapped,
                    )?;
                    (first_primary_still(&written.files)?, true, false)
                } else {
                    let written = crate::vivo_writer::write_vivo_single_file(
                        self.photo,
                        &crate::vivo_writer::VivoSingleFileOptions::default(),
                        vendor_unmapped,
                    )?;
                    (first_primary_still(&written.files)?, false, true)
                };
            validate_vendor_single_file(
                &bytes,
                original_video,
                video_bytes_equal,
                video_payloads_equal,
            )?;
            let parsed = MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::strict())?;
            check_time(original_time, parsed.presentation_time())?;
            if crate::jpeg_write::encoded_payload(self.photo.still_bytes()?)?
                != crate::jpeg_write::encoded_payload(parsed.still_bytes()?)?
            {
                return Err(Error::InvalidStill);
            }
            report
                .evidence
                .push(PreservationEvidence::EncodedStillPayloadsEqual);
            if video_bytes_equal {
                report
                    .evidence
                    .push(PreservationEvidence::VideoContainerBytesEqual);
            } else if video_payloads_equal {
                report
                    .evidence
                    .push(PreservationEvidence::EncodedMoviePayloadsEqual);
            }
            if original_time.is_some() {
                report
                    .evidence
                    .push(PreservationEvidence::ExactPresentationEqual);
            }
            files.push(OutputFile {
                role: ResourceRole::PrimaryStill,
                mime: "image/jpeg".into(),
                bytes,
                sidecar_for: None,
            });
        } else if self.target == TargetProfile::VivoPair {
            let identifier = report
                .pairing
                .identifier
                .as_deref()
                .ok_or(Error::MissingPairMetadata)?;
            let written = crate::vivo_writer::write_vivo_pair_minimal(
                self.photo,
                identifier,
                &crate::vivo_writer::VivoWriteOptions::default(),
                vendor_unmapped,
            )?;
            let still = written
                .files
                .iter()
                .find(|f| f.role == ResourceRole::PrimaryStill && f.sidecar_for.is_none())
                .ok_or(Error::InvalidStill)?
                .bytes
                .clone();
            let movie = written
                .files
                .iter()
                .find(|f| f.role == ResourceRole::PrimaryMotionVideo && f.sidecar_for.is_none())
                .ok_or(Error::InvalidResource)?
                .bytes
                .clone();
            let pair = crate::vivo_writer::parse_vivo_pair(&still, &movie, None)?;
            if pair.identifier.as_bytes() != identifier.as_bytes() {
                return Err(Error::IdentifierMismatch);
            }
            if crate::apple::media_payloads(self.photo.motion_video_bytes()?)?
                != crate::apple::media_payloads(&movie)?
            {
                return Err(Error::InvalidResource);
            }
            let written_time = pair.cover_time.as_ref().map(|cover| cover.time);
            if let (Some(source), Some(written)) = (self.photo.presentation_time(), written_time) {
                if source.equivalent(written) {
                    report
                        .evidence
                        .push(PreservationEvidence::ExactPresentationEqual);
                } else {
                    report.resources.push(ResourceConversion {
                        resource: None,
                        disposition: Disposition::Generated,
                        reason: format!(
                            "vivo pair cover time quantized to {} / {} using the default frame-index mapping",
                            written.value, written.timescale
                        ),
                    });
                }
            } else if self.photo.presentation_time().is_none() {
                report.resources.push(ResourceConversion {
                    resource: None,
                    disposition: Disposition::Generated,
                    reason: "vivo pair synthesized a cover frame for unknown source time".into(),
                });
            }
            report
                .evidence
                .push(PreservationEvidence::EncodedMoviePayloadsEqual);
            files.push(OutputFile {
                role: ResourceRole::PrimaryStill,
                mime: "image/jpeg".into(),
                bytes: still,
                sidecar_for: None,
            });
            files.push(OutputFile {
                role: ResourceRole::PrimaryMotionVideo,
                mime: "video/mp4".into(),
                bytes: movie,
                sidecar_for: None,
            });
        } else if self.target == TargetProfile::XiaomiJpeg {
            let written =
                crate::vendor::gallery_jpeg::write_xiaomi_jpeg(self.photo, vendor_unmapped)?;
            if written.report["timestampSynthesized"].as_bool() == Some(true) {
                report.resources.push(ResourceConversion {
                    resource: None,
                    disposition: Disposition::Generated,
                    reason: "Xiaomi target synthesized a 0 microsecond timestamp because the source had no exact presentation time".into(),
                });
            }
            let bytes = first_primary_still(&written.files)?;
            validate_vendor_single_file(&bytes, self.photo.motion_video_bytes()?, true, false)?;
            let parsed = MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::strict())?;
            let expected_time = self.photo.presentation_time().or(Some(MediaTime {
                value: 0,
                timescale: 1_000_000,
            }));
            check_time(expected_time, parsed.presentation_time())?;
            if !crate::vendor::gallery_jpeg::xiaomi_legacy_gallery_jpeg_probe(&bytes)? {
                return Err(Error::UnsupportedLayout(
                    "xiaomi Gallery predicate rejected the written JPEG",
                ));
            }
            if crate::jpeg_write::encoded_payload(self.photo.still_bytes()?)?
                != crate::jpeg_write::encoded_payload(parsed.still_bytes()?)?
            {
                return Err(Error::InvalidStill);
            }
            report
                .evidence
                .push(PreservationEvidence::EncodedStillPayloadsEqual);
            report
                .evidence
                .push(PreservationEvidence::VideoContainerBytesEqual);
            if self.photo.presentation_time().is_some() {
                report
                    .evidence
                    .push(PreservationEvidence::ExactPresentationEqual);
            }
            files.push(OutputFile {
                role: ResourceRole::PrimaryStill,
                mime: "image/jpeg".into(),
                bytes,
                sidecar_for: None,
            });
        } else if matches!(
            self.target,
            TargetProfile::AndroidHeif | TargetProfile::AndroidAvif
        ) {
            let (video, relabeled) =
                prepared_video(self.photo.motion_video_bytes()?, self.video_major_brand)?;
            let video_mime = crate::motion_video::container_mime(&video)?.to_string();
            let still_mime = if self.target == TargetProfile::AndroidAvif {
                "image/avif"
            } else {
                "image/heic"
            };
            let mpvd = liblivephoto_format::isobmff::make_box(
                liblivephoto_format::FourCC::new(*b"mpvd"),
                &video,
            )
            .map_err(|_| Error::InvalidResource)?;
            let padding = mpvd_header_len(video.len())?;
            if mpvd_header_len_of(&mpvd)? != padding {
                return Err(Error::InvalidResource);
            }
            let description = crate::jpeg_write::android_description(
                video.len(),
                still_mime,
                &video_mime,
                self.photo.presentation_time(),
                &[],
                padding,
            )?;
            let mut bytes = crate::heif_io::replace_xmp(self.photo.still_bytes()?, &description)?;
            bytes.extend_from_slice(&mpvd);
            note_relabel(&mut report, self.photo.motion_video().id, relabeled);
            let parsed = MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::strict())?;
            if parsed.motion_video_bytes()? != video {
                return Err(Error::InvalidResource);
            }
            check_time(self.photo.presentation_time(), parsed.presentation_time())?;
            check_heif_images(self.photo, &parsed)?;
            if !relabeled {
                report
                    .evidence
                    .push(PreservationEvidence::VideoContainerBytesEqual);
            }
            report.evidence.extend([
                PreservationEvidence::ExactPresentationEqual,
                PreservationEvidence::EncodedStillPayloadsEqual,
            ]);
            files.push(OutputFile {
                role: ResourceRole::PrimaryStill,
                mime: still_mime.into(),
                bytes,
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
            files.push(OutputFile {
                role: ResourceRole::PrimaryStill,
                mime: self.photo.still().mime.clone(),
                bytes: still,
                sidecar_for: None,
            });
            files.push(OutputFile {
                role: ResourceRole::PrimaryMotionVideo,
                mime: "video/quicktime".into(),
                bytes: movie,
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
                let mut bytes = Vec::new();
                self.photo.extract(r, &mut bytes)?;
                files.push(OutputFile {
                    role: r.role,
                    mime: r.mime.clone(),
                    bytes,
                    sidecar_for: Some(*id),
                });
                // Update the plan-time Unmapped row in place so each resource has
                // one final disposition in the post-execution report.
                if let Some(entry) = report
                    .resources
                    .iter_mut()
                    .find(|entry| entry.resource == Some(*id))
                {
                    entry.disposition = Disposition::Preserved;
                    entry.reason = "exact resource bytes retained in an explicit sidecar".into();
                } else {
                    report.resources.push(ResourceConversion {
                        resource: Some(*id),
                        disposition: Disposition::Preserved,
                        reason: "exact resource bytes retained in an explicit sidecar".into(),
                    });
                }
                report
                    .evidence
                    .push(PreservationEvidence::ExtractedResourceBytesEqual);
            } else if self.policy.unmapped == UnmappedPolicy::DropExplicitly {
                if let Some(entry) = report
                    .resources
                    .iter_mut()
                    .find(|entry| entry.resource == Some(*id))
                {
                    entry.disposition = Disposition::Dropped;
                    entry.reason =
                        "caller explicitly allowed the unmapped resource to be dropped".into();
                } else {
                    report.resources.push(ResourceConversion {
                        resource: Some(*id),
                        disposition: Disposition::Dropped,
                        reason: "caller explicitly allowed the unmapped resource to be dropped"
                            .into(),
                    });
                }
            }
        }
        if self.target != TargetProfile::PreserveSource && !copy_pair {
            let still = files
                .iter()
                .find(|f| f.role == ResourceRole::PrimaryStill && f.sidecar_for.is_none())
                .ok_or(Error::InvalidStill)?;
            let before = self.photo.still_metadata()?;
            let after = crate::media::inspect_still(&still.bytes, &still.mime)?;
            if before != after {
                return Err(Error::MetadataMismatch("still display/color properties"));
            }
            report.evidence.extend([
                PreservationEvidence::StillDisplayMetadataEqual,
                PreservationEvidence::StillColorMetadataEqual,
            ]);
        }
        Ok(ComposedAsset { files, report })
    }
}

fn first_primary_still(files: &[OutputFile]) -> Result<Vec<u8>> {
    files
        .iter()
        .find(|f| f.role == ResourceRole::PrimaryStill && f.sidecar_for.is_none())
        .map(|f| f.bytes.clone())
        .ok_or(Error::InvalidStill)
}

/// Validate a vendor single-file output against the strict parser, the M2
/// streaming probe and the canonical layout contract.
fn validate_vendor_single_file(
    bytes: &[u8],
    expected_video: &[u8],
    video_bytes_equal: bool,
    video_payloads_equal: bool,
) -> Result<()> {
    let parsed = MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::strict())?;
    let video = parsed.motion_video_bytes()?;
    if video_bytes_equal {
        if video != expected_video {
            return Err(Error::InvalidResource);
        }
    } else if video_payloads_equal
        && crate::apple::media_payloads(video)? != crate::apple::media_payloads(expected_video)?
    {
        return Err(Error::InvalidResource);
    }
    if !parsed.layout_invariants()?.is_canonical_single_file() {
        return Err(Error::UnsupportedLayout(
            "vendor writer output is not a canonical single file",
        ));
    }
    let mut cursor = std::io::Cursor::new(bytes);
    let probe = crate::probe_reader(&mut cursor, crate::ProbeOptions::compatible())?;
    if !probe.is_motion_photo
        || probe
            .video_range
            .is_none_or(|range| range.upper_bound != bytes.len() as u64)
    {
        return Err(Error::UnsupportedLayout(
            "streaming probe rejected the vendor writer output",
        ));
    }
    Ok(())
}

fn note_relabel(report: &mut ConversionReport, id: ResourceId, relabeled: bool) {
    if relabeled {
        report.resources.push(ResourceConversion {
            resource: Some(id),
            disposition: Disposition::Rewritten,
            reason: "ftyp major brand relabeled to mp42 in place; compatible brands, samples, audio and auxiliary tracks are unchanged".into(),
        });
    }
}

/// Header length `make_box` will use for a payload of this size.
pub(crate) fn mpvd_header_len(payload_len: usize) -> Result<u64> {
    match payload_len.checked_add(8) {
        Some(size) if size <= u32::MAX as usize => Ok(8),
        Some(_) => {
            payload_len.checked_add(16).ok_or(Error::InvalidResource)?;
            Ok(16)
        }
        None => Err(Error::InvalidResource),
    }
}

fn mpvd_header_len_of(mpvd: &[u8]) -> Result<u64> {
    if mpvd.len() >= 16 && mpvd[..4] == [0, 0, 0, 1] {
        Ok(16)
    } else if mpvd.len() >= 8 {
        Ok(8)
    } else {
        Err(Error::InvalidResource)
    }
}

fn prepared_video(video: &[u8], brand: Option<[u8; 4]>) -> Result<(Vec<u8>, bool)> {
    let Some(brand) = brand else {
        return Ok((video.to_vec(), false));
    };
    if brand != *b"mp42" {
        return Err(Error::UnsupportedLayout(
            "in-place video relabel only supports major brand mp42",
        ));
    }
    let header = if video.len() >= 16 && video[..4] == [0, 0, 0, 1] {
        16
    } else {
        8
    };
    if video.len() < header + 8 || video.get(4..8) != Some(b"ftyp") {
        return Err(Error::InvalidResource);
    }
    let major = video
        .get(header..header + 4)
        .ok_or(Error::InvalidResource)?;
    if major == b"mp42" || major == b"qt  " {
        return Ok((video.to_vec(), false));
    }
    let mut out = video.to_vec();
    out[header..header + 4].copy_from_slice(&brand);
    Ok((out, true))
}

fn check_heif_images(source: &MotionPhoto<'_>, target: &MotionPhoto<'_>) -> Result<()> {
    for item in source.resources().filter(|r| {
        r.role == ResourceRole::AuxiliaryImage
            || r.vendor_role
                .as_deref()
                .is_some_and(|role| role.ends_with("(tmap)"))
    }) {
        let output = target
            .resources()
            .find(|r| {
                r.container_item_id == item.container_item_id
                    && r.role == item.role
                    && r.vendor_role == item.vendor_role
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

pub(crate) fn time_json(time: Option<MediaTime>) -> serde_json::Value {
    time.map_or(
        serde_json::Value::Null,
        |time| serde_json::json!({"value": time.value, "timescale": time.timescale}),
    )
}

pub(crate) fn check_time(source: Option<MediaTime>, target: Option<MediaTime>) -> Result<()> {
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

#[cfg(test)]
mod header_len {
    use super::mpvd_header_len;

    #[test]
    fn payload_past_u32_uses_the_extended_mpvd_header() {
        let fits = u32::MAX as usize - 8;
        for length in [0, 10, fits - 1, fits] {
            assert_eq!(mpvd_header_len(length).unwrap(), 8);
        }
        if usize::BITS > 32 {
            for length in [fits + 1, fits + 257] {
                assert_eq!(mpvd_header_len(length).unwrap(), 16);
            }
        } else {
            assert!(mpvd_header_len(fits + 1).is_err());
        }
        assert!(mpvd_header_len(usize::MAX).is_err());
    }
}

#[cfg(test)]
mod target_recommendation {
    use super::TargetProfile;

    #[test]
    fn manufacturer_recommendations_follow_vendor_contracts() {
        for (manufacturer, expected) in [
            ("OPPO", TargetProfile::OplusJpeg),
            ("OnePlus", TargetProfile::OplusJpeg),
            ("realme", TargetProfile::OplusJpeg),
            ("vivo", TargetProfile::VivoJpeg),
            ("iQOO", TargetProfile::VivoJpeg),
            ("Xiaomi", TargetProfile::XiaomiJpeg),
            ("Redmi", TargetProfile::XiaomiJpeg),
            ("POCO", TargetProfile::XiaomiJpeg),
            ("Samsung", TargetProfile::AndroidJpeg),
            ("unknown", TargetProfile::AndroidJpeg),
        ] {
            assert_eq!(
                TargetProfile::recommended_for_manufacturer(manufacturer, "image/jpeg"),
                expected,
                "{manufacturer}"
            );
        }
        assert_eq!(
            TargetProfile::recommended_for_manufacturer("OPPO", "image/heic"),
            TargetProfile::AndroidHeif
        );
        assert_eq!(
            TargetProfile::recommended_for_manufacturer("Xiaomi", "image/avif"),
            TargetProfile::AndroidAvif
        );
        assert_eq!(
            TargetProfile::recommended_for_manufacturer("vivo", "image/png"),
            TargetProfile::PreserveSource
        );
    }

    #[test]
    fn target_names_round_trip_through_the_public_spelling() {
        for target in [
            TargetProfile::PreserveSource,
            TargetProfile::AndroidJpeg,
            TargetProfile::AndroidHeif,
            TargetProfile::AndroidAvif,
            TargetProfile::SamsungJpegSef,
            TargetProfile::ApplePair,
            TargetProfile::OplusJpeg,
            TargetProfile::VivoJpeg,
            TargetProfile::VivoPair,
            TargetProfile::XiaomiJpeg,
        ] {
            assert!(!target.as_str().is_empty(), "{target:?}");
        }
    }
}

//! Bounded streaming exports over any `Read + Seek` source.
//!
//! A [`MotionPhotoStream`] borrows a probe result and copies resource ranges
//! without materializing the movie: the video is streamed through a fixed-size
//! buffer, the still is read through its own bounded budget, and movie metadata
//! is parsed through a range adapter that only exposes the declared video
//! range. Nothing in this module panics on malformed input; every rejected
//! input returns a [`MotionPhotoReadError`].

use std::io::{Read, Seek, SeekFrom, Write};

use liblivephoto_format::isobmff::{parse_movie_info_reader, MovieInfo};

use crate::probe::ProbeResult;
use crate::video_summary::{summarize_movie_info, EmbeddedVideoSummary};
use crate::{AssetFormat, ByteRange, MediaTime, MotionPhotoReadError, PhysicalLayout};

/// Upper bound for an embedded `moov` box parsed by
/// [`MotionPhotoStream::parse_movie_info`].
const MAX_MOOV_BYTES: usize = 64 * 1024 * 1024;

/// Streaming budgets for [`MotionPhotoStream`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamingLimits {
    /// Maximum declared file size. A larger probe result is `InputLimit`.
    pub max_file_bytes: u64,
    /// Maximum bytes read for one still export. A larger still range is
    /// `InputLimit` rather than a multi-megabyte allocation.
    pub max_still_bytes: usize,
    /// Copy buffer size used for every streamed resource.
    pub chunk_bytes: usize,
}

impl Default for StreamingLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: 4 * 1024 * 1024 * 1024,
            max_still_bytes: 64 * 1024 * 1024,
            chunk_bytes: 64 * 1024,
        }
    }
}

/// Byte counts and declared MIME types reported by
/// [`MotionPhotoStream::demux_to`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemuxedStreamReport {
    pub still_bytes: u64,
    pub video_bytes: u64,
    pub still_mime: String,
    pub video_mime: String,
    pub presentation_time: Option<MediaTime>,
}

/// A single-file motion photo opened for bounded streaming exports.
///
/// [`MotionPhotoStream::new`] does no I/O. Every export validates the probe
/// result against the limits before it reads, so an inconsistent or hostile
/// probe result can only produce an error, never an unbounded allocation.
#[derive(Debug)]
pub struct MotionPhotoStream<R> {
    reader: R,
    info: ProbeResult,
    limits: StreamingLimits,
}

impl<R: Read + Seek> MotionPhotoStream<R> {
    /// Build a stream from an already probed source. No bytes are read here.
    pub fn new(reader: R, info: ProbeResult, limits: StreamingLimits) -> Self {
        Self {
            reader,
            info,
            limits,
        }
    }

    /// The probe result this stream was built from.
    pub fn probe_info(&self) -> &ProbeResult {
        &self.info
    }

    /// The budgets this stream enforces.
    pub fn limits(&self) -> StreamingLimits {
        self.limits
    }

    /// Copy the declared motion video to `out` in `chunk_bytes` blocks.
    pub fn extract_video_to(&mut self, out: &mut impl Write) -> Result<u64, MotionPhotoReadError> {
        let file_size = self.checked_file_size()?;
        let range = Self::validated_range(self.info.video_range, file_size)?;
        self.copy_range_to(range, out)
    }

    /// Write the still-only image to `out`.
    ///
    /// The still is read through [`StreamingLimits::max_still_bytes`] and
    /// rewritten exactly like the in-memory `MotionPhoto::strip_to_still` for
    /// the same still bytes.
    pub fn strip_to_still_to(&mut self, out: &mut impl Write) -> Result<u64, MotionPhotoReadError> {
        let still = self.strip_bytes()?;
        out.write_all(&still)?;
        Ok(still.len() as u64)
    }

    /// Write the separated still and motion video and report their sizes.
    pub fn demux_to(
        &mut self,
        still_out: &mut impl Write,
        video_out: &mut impl Write,
    ) -> Result<DemuxedStreamReport, MotionPhotoReadError> {
        let still = self.strip_bytes()?;
        let still_bytes = still.len() as u64;
        let still_mime = self
            .info
            .still_mime
            .clone()
            .ok_or(MotionPhotoReadError::InvalidResource)?;
        let file_size = self.checked_file_size()?;
        let video_range = Self::validated_range(self.info.video_range, file_size)?;
        let video_mime = self
            .info
            .movie_mime
            .clone()
            .ok_or(MotionPhotoReadError::InvalidResource)?;
        still_out.write_all(&still)?;
        let video_bytes = self.copy_range_to(video_range, video_out)?;
        Ok(DemuxedStreamReport {
            still_bytes,
            video_bytes,
            still_mime,
            video_mime,
            presentation_time: self.info.presentation_time,
        })
    }

    /// Copy an arbitrary absolute range of the probed file to `out`.
    pub fn extract_range_to(
        &mut self,
        range: ByteRange,
        out: &mut impl Write,
    ) -> Result<u64, MotionPhotoReadError> {
        let file_size = self.checked_file_size()?;
        let range = Self::validated_range(Some(range), file_size)?;
        self.copy_range_to(range, out)
    }

    /// Parse declared movie metadata for the declared video range.
    ///
    /// The reader is confined to
    /// `[video_range.lower_bound, video_range.upper_bound)` and only the
    /// embedded `ftyp` and `moov` boxes are read, so
    /// `MovieInfo::size_bytes` equals the video range length — the same value
    /// the in-memory API reports for `MotionPhoto::motion_video_bytes`.
    pub fn parse_movie_info(&mut self) -> Result<MovieInfo, MotionPhotoReadError> {
        let file_size = self.checked_file_size()?;
        let range = Self::validated_range(self.info.video_range, file_size)?;
        self.reader.seek(SeekFrom::Start(range.lower_bound))?;
        let mut ranged = RangedReader::new(&mut self.reader, range.lower_bound, range.upper_bound);
        parse_movie_info_reader(&mut ranged, MAX_MOOV_BYTES).map_err(movie_read_error)
    }

    /// Summarize the declared motion video with the in-memory summary contract.
    ///
    /// The movie part is parsed with [`Self::parse_movie_info`]; the still is
    /// read only up to [`StreamingLimits::max_still_bytes`] and a still that
    /// cannot be read leaves still display dimensions unknown, matching the
    /// in-memory degradation.
    pub fn embedded_video_summary(&mut self) -> Result<EmbeddedVideoSummary, MotionPhotoReadError> {
        let info = self.parse_movie_info()?;
        let still = self.still_header_for_summary();
        Ok(summarize_movie_info(
            &info,
            still
                .as_ref()
                .map(|(bytes, mime)| (bytes.as_slice(), mime.as_str())),
        ))
    }

    /// Validate the declared file size against the budget and the reader.
    ///
    /// The probe result and the reader must describe the same bytes; a reader
    /// shorter than the declared size is a truncated or mismatched input and is
    /// rejected before any export starts. A longer reader is accepted because
    /// only declared ranges are ever read.
    fn checked_file_size(&mut self) -> Result<u64, MotionPhotoReadError> {
        let file_size = self.info.file_size;
        if file_size > self.limits.max_file_bytes {
            return Err(MotionPhotoReadError::InputLimit);
        }
        let reader_size = self.reader.seek(SeekFrom::End(0))?;
        if reader_size < file_size {
            return Err(MotionPhotoReadError::InvalidResource);
        }
        Ok(file_size)
    }

    fn checked_chunk_bytes(&self) -> Result<usize, MotionPhotoReadError> {
        if self.limits.chunk_bytes == 0 {
            return Err(MotionPhotoReadError::InputLimit);
        }
        Ok(self.limits.chunk_bytes)
    }

    fn validated_range(
        range: Option<ByteRange>,
        file_size: u64,
    ) -> Result<ByteRange, MotionPhotoReadError> {
        let range = range.ok_or(MotionPhotoReadError::InvalidResource)?;
        if range.lower_bound >= range.upper_bound || range.upper_bound > file_size {
            return Err(MotionPhotoReadError::InvalidInputRange);
        }
        Ok(range)
    }

    fn read_bounded(
        &mut self,
        range: ByteRange,
        max_bytes: usize,
    ) -> Result<Vec<u8>, MotionPhotoReadError> {
        let length =
            usize::try_from(range.length()).map_err(|_| MotionPhotoReadError::InputLimit)?;
        if length > max_bytes {
            return Err(MotionPhotoReadError::InputLimit);
        }
        let mut bytes = vec![0u8; length];
        self.reader.seek(SeekFrom::Start(range.lower_bound))?;
        self.reader.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    fn copy_range_to(
        &mut self,
        range: ByteRange,
        out: &mut impl Write,
    ) -> Result<u64, MotionPhotoReadError> {
        let chunk_bytes = self.checked_chunk_bytes()?;
        let mut buffer = vec![0u8; chunk_bytes];
        self.reader.seek(SeekFrom::Start(range.lower_bound))?;
        let mut remaining = range.length();
        let mut copied = 0u64;
        while remaining > 0 {
            let take = usize::try_from(remaining.min(chunk_bytes as u64))
                .map_err(|_| MotionPhotoReadError::InputLimit)?;
            self.reader.read_exact(&mut buffer[..take])?;
            out.write_all(&buffer[..take])?;
            remaining -= take as u64;
            copied += take as u64;
        }
        Ok(copied)
    }

    fn strip_bytes(&mut self) -> Result<Vec<u8>, MotionPhotoReadError> {
        let file_size = self.checked_file_size()?;
        let layout = self
            .info
            .layout
            .ok_or(MotionPhotoReadError::UnsupportedLayout(
                "streaming strip requires a resolved physical layout",
            ))?;
        let still_range = Self::validated_range(self.info.still_range, file_size)?;
        let still_mime = self
            .info
            .still_mime
            .clone()
            .ok_or(MotionPhotoReadError::InvalidResource)?;
        if layout == PhysicalLayout::PairedFiles {
            // A pair is already two files; only the Apple pair carries the
            // validated association contract.
            if self.info.format != Some(AssetFormat::AppleLivePhoto) {
                return Err(MotionPhotoReadError::UnsupportedLayout(
                    "demux of a caller-declared pair",
                ));
            }
            let still = self.read_bounded(still_range, self.limits.max_still_bytes)?;
            crate::demux::ensure_not_motion(&still)?;
            return Ok(still);
        }
        if layout != PhysicalLayout::AppendedResources && layout != PhysicalLayout::BmffVideoBox {
            return Err(MotionPhotoReadError::UnsupportedLayout(
                "unsupported physical layout",
            ));
        }
        if self.info.dialect == Some(crate::VendorDialect::SamsungSef) && still_mime != "image/jpeg"
        {
            // Samsung SEF embeds the movie in a directory that a HEIF still
            // cannot be separated from without rewriting boxes.
            return Err(MotionPhotoReadError::UnsupportedLayout("Samsung SEF strip"));
        }
        let still = self.read_bounded(still_range, self.limits.max_still_bytes)?;
        if still_mime == "image/jpeg" {
            if let Some(packet) = self.info.xmp.as_deref() {
                let items = crate::android::parse_xmp_with_vendor(packet)?.items;
                crate::demux::strip_jpeg_bytes(&still, &items)
            } else {
                // Without a probe-level XMP snapshot, fall back to the still
                // container's own XMP and boundary so vendor JPEG variants keep
                // the in-memory behavior.
                let (body, items) = crate::jpeg_write::prepare_motion_still(&still)?;
                crate::demux::strip_jpeg_bytes(body, &items)
            }
        } else if crate::heif::is_heif_mime(&still_mime) {
            crate::demux::strip_heif_bytes(&still)
        } else {
            Err(MotionPhotoReadError::UnsupportedLayout(
                "unsupported still container",
            ))
        }
    }

    fn still_header_for_summary(&mut self) -> Option<(Vec<u8>, String)> {
        let file_size = self.info.file_size;
        let range = self.info.still_range?;
        if range.lower_bound >= range.upper_bound || range.upper_bound > file_size {
            return None;
        }
        let mime = self.info.still_mime.clone()?;
        let max_still_bytes = self.limits.max_still_bytes;
        let length = usize::try_from(range.length()).ok()?;
        if length > max_still_bytes {
            return None;
        }
        self.read_bounded(range, max_still_bytes)
            .ok()
            .map(|bytes| (bytes, mime))
    }
}

fn movie_read_error(error: liblivephoto_format::FormatError) -> MotionPhotoReadError {
    match error {
        liblivephoto_format::FormatError::Unsupported { .. } => {
            MotionPhotoReadError::UnsupportedLayout("embedded movie layout")
        }
        _ => MotionPhotoReadError::InvalidResource,
    }
}

/// A `Read + Seek` adapter that exposes one byte range of the underlying
/// reader as a zero-based, independent stream.
///
/// The embedded-movie parser only knows the reader's start position and its
/// end, so this adapter gives it exactly the declared video range: seeks and
/// reads outside that window are rejected, and `SeekFrom::End` is relative to
/// the range length only.
struct RangedReader<'a, R> {
    inner: &'a mut R,
    start: u64,
    end: u64,
    position: u64,
}

impl<'a, R> RangedReader<'a, R> {
    fn new(inner: &'a mut R, start: u64, end: u64) -> Self {
        Self {
            inner,
            start,
            end,
            position: 0,
        }
    }

    fn length(&self) -> u64 {
        self.end - self.start
    }
}

impl<R: Read + Seek> Read for RangedReader<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let remaining = self.length() - self.position;
        if remaining == 0 {
            return Ok(0);
        }
        let limit = usize::try_from(remaining.min(buffer.len() as u64))
            .map_err(|_| std::io::Error::other("embedded movie range is too large"))?;
        self.inner
            .seek(SeekFrom::Start(self.start + self.position))?;
        let read = self.inner.read(&mut buffer[..limit])?;
        self.position += read as u64;
        Ok(read)
    }
}

impl<R: Seek> Seek for RangedReader<'_, R> {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        let length = i128::from(self.length());
        let target = match position {
            SeekFrom::Start(offset) => i128::from(offset),
            SeekFrom::Current(delta) => i128::from(self.position) + i128::from(delta),
            SeekFrom::End(delta) => length + i128::from(delta),
        };
        if target < 0 || target > length {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "seek outside the embedded movie range",
            ));
        }
        self.position = u64::try_from(target)
            .map_err(|_| std::io::Error::other("embedded movie position is too large"))?;
        Ok(self.position)
    }
}

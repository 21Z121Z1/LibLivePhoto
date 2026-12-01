//! Isolated foreign pointer/ABI boundary. The Core, Formats, operation interface
//! and WASM bridge retain their unsafe-code prohibition. No foreign pointers or
//! JNI objects escape a call; Rust owns responses until the matching free call.
#![deny(unsafe_op_in_unsafe_fn)]
use liblivephoto_interface::{process, OperationResult, MAX_INPUT};
use std::{
    ffi::c_void,
    panic::{catch_unwind, AssertUnwindSafe},
};
struct Response(Vec<u8>);
fn failure(code: &str, message: &str) -> Vec<u8> {
    OperationResult::failure(code, message)
        .into_envelope()
        .expect("fixed error response fits protocol budget")
}
fn execute(request: &[u8], primary: &[u8], movie: &[u8]) -> Vec<u8> {
    match catch_unwind(AssertUnwindSafe(|| {
        let request = std::str::from_utf8(request).map_err(|_| "request is not UTF-8")?;
        process(request, primary, movie).into_envelope()
    })) {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(e)) => failure("nativeError", &e),
        Err(_) => failure(
            "nativePanic",
            "native operation panicked; no output was published",
        ),
    }
}
#[no_mangle]
pub extern "C" fn llp_api_version() -> u32 {
    1
}
/// # Safety
/// Non-null inputs must point to immutable readable buffers of their stated
/// lengths for this call. A null pointer is accepted only when its length is 0.
/// The returned opaque handle must be freed exactly once with llp_response_free.
#[no_mangle]
pub unsafe extern "C" fn llp_process(
    request: *const u8,
    request_len: usize,
    primary: *const u8,
    primary_len: usize,
    movie: *const u8,
    movie_len: usize,
) -> *mut c_void {
    let bytes = if request_len > 1024 * 1024
        || primary_len
            .checked_add(movie_len)
            .is_none_or(|n| n > MAX_INPUT)
    {
        failure("inputLimit", "native input budget exceeded")
    } else if (request.is_null() && request_len > 0)
        || (primary.is_null() && primary_len > 0)
        || (movie.is_null() && movie_len > 0)
    {
        failure("invalidPointer", "null pointer with nonzero input length")
    } else {
        // SAFETY: The foreign caller contract above guarantees readable input spans;
        // zero-length spans use a real Rust empty slice instead of a null raw slice.
        let req = if request_len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(request, request_len) }
        };
        let image = if primary_len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(primary, primary_len) }
        };
        let video = if movie_len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(movie, movie_len) }
        };
        execute(req, image, video)
    };
    Box::into_raw(Box::new(Response(bytes))).cast()
}
/// # Safety
/// response must be null or a live handle returned by llp_process. The returned
/// bytes remain valid and immutable until that handle is freed.
#[no_mangle]
pub unsafe extern "C" fn llp_response_data(response: *const c_void) -> *const u8 {
    if response.is_null() {
        std::ptr::null()
    } else {
        unsafe { &*response.cast::<Response>() }.0.as_ptr()
    }
}
/// # Safety
/// response must be null or a live handle returned by llp_process.
#[no_mangle]
pub unsafe extern "C" fn llp_response_len(response: *const c_void) -> usize {
    if response.is_null() {
        0
    } else {
        unsafe { &*response.cast::<Response>() }.0.len()
    }
}
/// # Safety
/// response must be null or an unfreed handle returned by llp_process. No spans
/// obtained from it may be used afterward, and it must not be freed twice.
#[no_mangle]
pub unsafe extern "C" fn llp_response_free(response: *mut c_void) {
    if !response.is_null() {
        drop(unsafe { Box::from_raw(response.cast::<Response>()) });
    }
}

#[cfg(unix)]
use jni::sys::{jint, jlong};
use jni::{
    objects::{JByteArray, JClass, JString},
    sys::jbyteArray,
    JNIEnv,
};
#[cfg(unix)]
use std::io::{Read, Seek, SeekFrom, Write};
#[cfg(unix)]
use std::os::fd::{FromRawFd, RawFd};
#[cfg(unix)]
use std::os::unix::fs::FileExt;
#[no_mangle]
pub extern "system" fn Java_org_liblivephoto_NativeEngine_nativeProcess(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    request: JString<'_>,
    primary: JByteArray<'_>,
    movie: JByteArray<'_>,
) -> jbyteArray {
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<Vec<u8>, String> {
        let first = env.get_array_length(&primary).map_err(|e| e.to_string())? as usize;
        let second = env.get_array_length(&movie).map_err(|e| e.to_string())? as usize;
        if first.checked_add(second).is_none_or(|n| n > MAX_INPUT) {
            return Ok(failure(
                "inputLimit",
                "JNI byte-array input budget exceeded",
            ));
        }
        let chars = env
            .call_method(&request, "length", "()I", &[])
            .and_then(|v| v.i())
            .map_err(|e| e.to_string())?;
        if chars < 0 || chars as usize > 1024 * 1024 {
            return Ok(failure(
                "inputLimit",
                "JNI request character budget exceeded",
            ));
        }
        let request: String = env.get_string(&request).map_err(|e| e.to_string())?.into();
        if request.len() > 1024 * 1024 {
            return Ok(failure("inputLimit", "JNI request budget exceeded"));
        }
        let primary = env
            .convert_byte_array(&primary)
            .map_err(|e| e.to_string())?;
        let movie = env.convert_byte_array(&movie).map_err(|e| e.to_string())?;
        Ok(execute(request.as_bytes(), &primary, &movie))
    }));
    let bytes = match result {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(e)) => failure("jniError", &e),
        Err(_) => failure("nativePanic", "JNI operation panicked"),
    };
    // Preserve an existing JVM exception (including OOM); do not replace it with
    // a fabricated success response or clear it. JNI locals die with this call.
    if env.exception_check().unwrap_or(true) {
        return std::ptr::null_mut();
    }
    env.byte_array_from_slice(&bytes)
        .map(|b| b.into_raw())
        .unwrap_or(std::ptr::null_mut())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn c_abi_handles_valid_and_null_inputs_without_leaking_owned_response() {
        let request = br#"{"action":"version"}"#;
        unsafe {
            let handle = llp_process(
                request.as_ptr(),
                request.len(),
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
            );
            let data =
                std::slice::from_raw_parts(llp_response_data(handle), llp_response_len(handle));
            assert!(data.starts_with(b"LLP1"));
            llp_response_free(handle);
            let bad = llp_process(
                std::ptr::null(),
                3,
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
            );
            assert!(!bad.is_null());
            llp_response_free(bad);
            llp_response_free(std::ptr::null_mut());
        }
    }
}

/// A Read + Seek window over a caller-owned file descriptor. The descriptor is
/// never closed by this wrapper: the host owns it. Used only for bounded
/// streaming operations so the complete file is not snapshotted into bytes.
#[cfg(unix)]
pub(crate) struct RangeReader {
    file: std::mem::ManuallyDrop<std::fs::File>,
    start: u64,
    length: u64,
    position: u64,
}

#[cfg(unix)]
impl RangeReader {
    fn new(fd: RawFd, offset: u64, length: u64) -> std::io::Result<Self> {
        if fd < 0 || length == 0 || offset.checked_add(length).is_none() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid streaming input range",
            ));
        }
        // SAFETY: the foreign caller owns the descriptor for the duration of
        // this call; ManuallyDrop prevents this wrapper from closing it.
        let file = unsafe { std::mem::ManuallyDrop::new(std::fs::File::from_raw_fd(fd)) };
        let size = file.metadata()?.len();
        if offset.checked_add(length).is_none_or(|end| end > size) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "streaming range exceeds the descriptor size",
            ));
        }
        Ok(Self {
            file,
            start: offset,
            length,
            position: 0,
        })
    }
}

#[cfg(unix)]
impl Read for RangeReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.position >= self.length || buffer.is_empty() {
            return Ok(0);
        }
        let remaining = self.length - self.position;
        let wanted = usize::try_from(remaining.min(buffer.len() as u64)).unwrap_or(buffer.len());
        let read = self
            .file
            .read_at(&mut buffer[..wanted], self.start + self.position)?;
        self.position += read as u64;
        Ok(read)
    }
}

#[cfg(unix)]
impl Seek for RangeReader {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        let next = match position {
            SeekFrom::Start(value) => i128::from(value),
            SeekFrom::Current(delta) => i128::from(self.position) + i128::from(delta),
            SeekFrom::End(delta) => i128::from(self.length) + i128::from(delta),
        };
        if next < 0 || next > i128::from(self.length) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "streaming seek outside the input range",
            ));
        }
        self.position = u64::try_from(next).unwrap_or(self.length);
        Ok(self.position)
    }
}

#[cfg(unix)]
fn stream_request(env: &mut JNIEnv<'_>, request: &JString<'_>) -> Result<String, String> {
    env.get_string(request)
        .map(Into::<String>::into)
        .map_err(|error| error.to_string())
}

#[cfg(unix)]
fn probe_fd_bytes(request: &str, fd: RawFd, offset: u64, length: u64) -> Vec<u8> {
    let mut output = Vec::new();
    let mut reader = match RangeReader::new(fd, offset, length) {
        Ok(reader) => reader,
        Err(error) => {
            return failure("inputLimit", &error.to_string());
        }
    };
    match liblivephoto_interface::process_streaming_reader(request, &mut reader, &mut output) {
        Ok(()) => output,
        Err(error) => failure("streamingError", &error.to_string()),
    }
}

/// Probe a caller-owned descriptor without snapshotting the whole file.
#[cfg(unix)]
#[no_mangle]
pub extern "system" fn Java_org_liblivephoto_NativeEngine_nativeProbeFd(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    request: JString<'_>,
    fd: jint,
    offset: jlong,
    length: jlong,
) -> jbyteArray {
    let output = catch_unwind(AssertUnwindSafe(|| -> Result<Vec<u8>, String> {
        let request = stream_request(&mut env, &request)?;
        if request.len() > 1024 * 1024 {
            return Ok(failure("inputLimit", "streaming request budget exceeded"));
        }
        let offset = u64::try_from(offset).map_err(|_| "negative streaming offset")?;
        let length = u64::try_from(length).map_err(|_| "negative streaming length")?;
        Ok(probe_fd_bytes(&request, fd, offset, length))
    }))
    .unwrap_or_else(|_| Err("streaming probe panicked".into()));
    match output {
        Ok(bytes) => env
            .byte_array_from_slice(&bytes)
            .map(|array| array.into_raw())
            .unwrap_or(std::ptr::null_mut()),
        Err(error) => {
            let bytes = failure("streamingError", &error);
            env.byte_array_from_slice(&bytes)
                .map(|array| array.into_raw())
                .unwrap_or(std::ptr::null_mut())
        }
    }
}

/// Run one streaming action and write its complete LLP1 envelope to the output
/// descriptor. Returns 0 for a handled response (including a failure envelope)
/// and 1 when no envelope could be produced.
#[cfg(unix)]
#[no_mangle]
pub extern "system" fn Java_org_liblivephoto_NativeEngine_nativeProcessStreamFd(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    request: JString<'_>,
    input_fd: jint,
    offset: jlong,
    length: jlong,
    output_fd: jint,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
        let request = stream_request(&mut env, &request)?;
        if request.len() > 1024 * 1024 {
            return Err("streaming request budget exceeded".into());
        }
        let offset = u64::try_from(offset).map_err(|_| "negative streaming offset")?;
        let length = u64::try_from(length).map_err(|_| "negative streaming length")?;
        if output_fd < 0 {
            return Err("invalid streaming output descriptor".into());
        }
        let mut reader = RangeReader::new(input_fd, offset, length).map_err(|e| e.to_string())?;
        // SAFETY: the service owns this pipe descriptor for the call duration;
        // ManuallyDrop keeps it out of this wrapper's ownership.
        let mut output =
            unsafe { std::mem::ManuallyDrop::new(std::fs::File::from_raw_fd(output_fd)) };
        liblivephoto_interface::process_streaming_reader(&request, &mut reader, &mut *output)
            .map_err(|e| e.to_string())?;
        output.flush().map_err(|e| e.to_string())
    }))
    .map(|result| match result {
        Ok(()) => 0,
        Err(_) => 1,
    })
    .unwrap_or(1)
}

#[cfg(all(test, unix))]
mod streaming_tests {
    use super::RangeReader;
    use std::io::{Read, Seek, SeekFrom};

    #[test]
    fn range_reader_seeks_and_reads_only_its_window() {
        let path = std::env::temp_dir().join(format!(
            "llp-range-reader-{}-{}.bin",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, b"0123456789abcdef").unwrap();
        let mut file = std::fs::File::open(&path).unwrap();
        file.seek(SeekFrom::Start(2)).unwrap();
        let fd = std::os::fd::AsRawFd::as_raw_fd(&file);
        let mut reader = RangeReader::new(fd, 4, 6).unwrap();
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"456789");
        reader.seek(SeekFrom::Start(0)).unwrap();
        let mut one = [0u8; 3];
        reader.read_exact(&mut one).unwrap();
        assert_eq!(&one, b"456");
        assert!(reader.seek(SeekFrom::Start(7)).is_err());
        assert_eq!(file.stream_position().unwrap(), 2);
        drop(file);
        std::fs::remove_file(path).unwrap();
    }
}

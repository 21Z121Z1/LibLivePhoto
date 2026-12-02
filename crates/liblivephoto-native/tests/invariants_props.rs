use livephoto_native::{
    llp_api_version, llp_process, llp_response_data, llp_response_free, llp_response_len,
};
use std::{ffi::c_void, ptr};

struct OwnedResponse(*mut c_void);

impl OwnedResponse {
    fn bytes(&self) -> &[u8] {
        assert!(!self.0.is_null());
        unsafe { std::slice::from_raw_parts(llp_response_data(self.0), llp_response_len(self.0)) }
    }
}

impl Drop for OwnedResponse {
    fn drop(&mut self) {
        unsafe { llp_response_free(self.0) };
    }
}

#[test]
fn c_abi_validates_null_spans_and_keeps_owned_responses_independent() {
    assert_eq!(llp_api_version(), 1);
    unsafe {
        assert!(llp_response_data(ptr::null()).is_null());
        assert_eq!(llp_response_len(ptr::null()), 0);
        llp_response_free(ptr::null_mut());
    }
    let request = b"{\"action\":\"version\"}";
    let (start, length) = (request.as_ptr(), request.len());
    let empty = ptr::null();
    let valid = OwnedResponse(unsafe { llp_process(start, length, empty, 0, empty, 0) });
    let readback = valid.bytes().to_vec();
    assert!(readback.starts_with(b"LLP1"));
    for invalid_length in [1, 4, 19, 65_536] {
        for (request, primary, movie) in [
            ((empty, invalid_length), (empty, 0), (empty, 0)),
            ((start, length), (empty, invalid_length), (empty, 0)),
            ((start, length), (empty, 0), (empty, invalid_length)),
        ] {
            let result = OwnedResponse(unsafe {
                llp_process(request.0, request.1, primary.0, primary.1, movie.0, movie.1)
            });
            assert!(result.bytes().starts_with(b"LLP1"));
            assert!(result
                .bytes()
                .windows(b"invalidPointer".len())
                .any(|field| field == b"invalidPointer"));
        }
    }
    assert_eq!(valid.bytes(), readback);
    let too_large =
        OwnedResponse(unsafe { llp_process(start, length, empty, usize::MAX, empty, 1) });
    assert!(too_large
        .bytes()
        .windows(b"inputLimit".len())
        .any(|field| field == b"inputLimit"));
}

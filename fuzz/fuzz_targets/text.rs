//! Bytes before they are text: UTF-8 with any number of byte order marks, or
//! UTF-16 as Windows PowerShell writes it.
#![no_main]
use libfuzzer_sys::fuzz_target;
use lyot_fuzz::model;

fuzz_target!(|data: &[u8]| {
    let ours = model::decode(data);
    let theirs = lyot::engine::text(data.to_vec());
    assert_eq!(theirs, ours, "bytes were read as different text");
});

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    vitagene_fuzz::fuzz_persistence_cas_envelope(data);
});

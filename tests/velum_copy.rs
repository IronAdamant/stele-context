//! Verifies the embedded Velum core subset under `src/velum/` matches its
//! pinned Velum v0.3.4 release hashes (CRLF-normalised).

use std::fs;
use std::path::Path;
use stele_context::velum::crypto::sha256_hex;

const EXPECTED_FILES: &[(&str, &str)] = &[
    (
        "compact.rs",
        "f921bdfe8708f3e95f95b5a8bdba7826728ecf39a0a60de7ac1661aedf40e82e",
    ),
    (
        "crypto.rs",
        "2a776531d786a0f01cc657cc6020f3a1a9c5aa1c97a8e419c0086e1bf50cebfd",
    ),
    (
        "health.rs",
        "77e2f54b859266d7f2dec6a0576b89588ba65de3236a8052f1c736e8336158cf",
    ),
    (
        "json.rs",
        "4e130db194726393f9d8ff383b94ba596b7052b6535a1e75c4088bc22fd7c0be",
    ),
    (
        "json_parse.rs",
        "c514d82dc0007cb31761d68683a041f3c139bb2e2612b581a46e8d6a56d3e989",
    ),
    (
        "root.rs",
        "dfdad08d597fc9a9f80e6bab7831c61f90e4560ecbc3dee182372dff03dd8a7e",
    ),
];

fn normalize_crlf(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

#[test]
fn velum_subset_matches_pinned_hashes() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/velum");
    for &(name, expected) in EXPECTED_FILES {
        let raw = fs::read(dir.join(name)).unwrap_or_else(|e| panic!("read {name}: {e}"));
        let actual = sha256_hex(&normalize_crlf(&raw));
        assert_eq!(
            actual, expected,
            "src/velum/{name} drifted from pinned Velum v0.3.4 release"
        );
    }
}

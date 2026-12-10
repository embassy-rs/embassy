//! Generates the vector tables in `$OUT_DIR/vectors.rs` and the byte blobs
//! they point into, one per suite, `$OUT_DIR/blob<n>.bin`.
//!
//! Two sources: a Wycheproof checkout (fetched at a pinned commit), and vectors computed here
//! with the RustCrypto crates for the algorithms Wycheproof has no file for:
//!
//! - plain digests
//! - SHAKE128/SHAKE256 extendable output
//! - AES-ECB
//! - AES-CTR
//! - ChaCha
//! - ChaCha-Poly1305
//! - CCM with a long AAD
//! - curve arithmetic
//! - known answers on more curves
//! - raw RSA
//! - X25519 key generation
//! - Ed25519 signing

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

use crypto_bigint::{BoxedUint, ConcatenatingMul, Resize};
use flate2::read::GzDecoder;
use serde_json::Value;

// =============================================================================
// Output
// =============================================================================

/// Every byte string of a suite lives in one blob per suite, so the linker
/// drops the vectors of the suites a binary does not call. Identical strings
/// within a suite (keys shared by a test group, ...) are stored once.
struct Out {
    out_dir: PathBuf,
    blob: Vec<u8>,
    dedup: HashMap<Vec<u8>, usize>,
    src: String,
    blobs: u32,
}

impl Out {
    fn new(out_dir: &Path) -> Self {
        Self {
            out_dir: out_dir.to_path_buf(),
            blob: Vec::new(),
            dedup: HashMap::new(),
            src: String::new(),
            blobs: 0,
        }
    }

    /// A `&'static [u8]` expression for `bytes`, into the blob of the suite being built.
    fn bytes(&mut self, bytes: &[u8]) -> String {
        if bytes.is_empty() {
            return "&[]".into();
        }
        let off = match self.dedup.get(bytes) {
            Some(&off) => off,
            None => {
                let off = self.blob.len();
                self.blob.extend_from_slice(bytes);
                self.dedup.insert(bytes.to_vec(), off);
                off
            }
        };
        format!("sub(BLOB, {off}, {})", bytes.len())
    }

    /// Write out the blob the `bytes` calls since the last flush went into,
    /// and return the name of its static.
    fn flush_blob(&mut self) -> String {
        let name = format!("blob{}.bin", self.blobs);
        self.blobs += 1;
        fs::write(self.out_dir.join(&name), &self.blob).unwrap();
        self.blob.clear();
        self.dedup.clear();
        name
    }

    /// Emit a suite from the cases formatted so far. The cases must have been
    /// formatted (their `bytes` calls made) since the previous suite.
    fn suite<T: AsRef<str>>(&mut self, name: &str, ty: &str, cases: impl IntoIterator<Item = T>) {
        let mut body = String::new();
        let mut n = 0;
        for c in cases {
            writeln!(body, "        {},", c.as_ref()).unwrap();
            n += 1;
        }
        assert!(n > 0, "empty suite {name}");
        let blob = self.flush_blob();
        writeln!(
            self.src,
            "pub static {}: Suite<{ty}> = {{
    static BLOB: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{blob}\"));
    Suite {{ name: {name:?}, cases: &[\n{body}    ] }}\n}};",
            name.to_uppercase()
        )
        .unwrap();
    }
}

fn hex(s: &str) -> Vec<u8> {
    assert!(s.len() % 2 == 0, "odd hex: {s}");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn expected(result: &str) -> &'static str {
    match result {
        "valid" => "Expected::Valid",
        "invalid" => "Expected::Invalid",
        "acceptable" => "Expected::Acceptable",
        other => panic!("unknown result {other}"),
    }
}

// =============================================================================
// Wycheproof
// =============================================================================

const WYCHEPROOF_URL: &str = "https://github.com/C2SP/wycheproof";
const WYCHEPROOF_COMMIT: &str = "3fa63dd0344abb611f1fb1d77e119938603ea230";
/// The archive of [`WYCHEPROOF_COMMIT`]: one request, no `git` needed.
const WYCHEPROOF_TARBALL: &str = "https://codeload.github.com/C2SP/wycheproof/tar.gz";
/// How long the tarball request may take before giving up on it.
const WYCHEPROOF_TIMEOUT: Duration = Duration::from_secs(300);

struct Wycheproof {
    dir: PathBuf,
}

impl Wycheproof {
    /// The `testvectors_v1` directory of a checkout at [`WYCHEPROOF_COMMIT`].
    ///
    /// Fetched as a tarball of the commit into `OUT_DIR` on first use, and
    /// extracted there; when that fails, it falls back to a shallow `git`
    /// clone. Set `WYCHEPROOF_DIR` to the root of an existing checkout to
    /// build offline.
    fn checkout(out_dir: &Path) -> Self {
        println!("cargo:rerun-if-env-changed=WYCHEPROOF_DIR");
        let root = match env::var_os("WYCHEPROOF_DIR") {
            Some(dir) => PathBuf::from(dir),
            None => {
                let root = out_dir.join("wycheproof");
                let stamp = root.join(".embassy-commit");
                if fs::read_to_string(&stamp).ok().as_deref() != Some(WYCHEPROOF_COMMIT) {
                    let _ = fs::remove_dir_all(&root);
                    fs::create_dir_all(&root).unwrap();
                    if let Err(why) = fetch_tarball(&root) {
                        eprintln!("cargo:warning=Wycheproof tarball unavailable ({why}), cloning instead");
                        git_clone(&root);
                    }
                    fs::write(&stamp, WYCHEPROOF_COMMIT).unwrap();
                }
                root
            }
        };
        Self {
            dir: root.join("testvectors_v1"),
        }
    }

    fn load(&self, name: &str) -> Value {
        let path = self.dir.join(format!("{name}_test.json"));
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read the vectors of {name} from {}: {e}", path.display()));
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("cannot parse {}: {e}", path.display()))
    }

    /// Every (group, test) pair of the file.
    fn tests(&self, name: &str) -> Vec<(Value, Value)> {
        let file = self.load(name);
        let mut out = Vec::new();
        for group in file["testGroups"].as_array().unwrap() {
            for test in group["tests"].as_array().unwrap() {
                out.push((group.clone(), test.clone()));
            }
        }
        out
    }
}

/// Fetch the tarball of [`WYCHEPROOF_COMMIT`] and unpack `testvectors_v1` from
/// it into `root`.
///
/// The response is a gzip'd tar stream, so it is decoded and unpacked as it
/// arrives: nothing but the vectors this script reads is written, and no part
/// of the archive is held whole.
fn fetch_tarball(root: &Path) -> Result<(), String> {
    let url = format!("{WYCHEPROOF_TARBALL}/{WYCHEPROOF_COMMIT}");
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(WYCHEPROOF_TIMEOUT))
        .build()
        .new_agent();
    let response = agent.get(&url).call().map_err(|e| format!("GET {url}: {e}"))?;
    let mut archive = tar::Archive::new(GzDecoder::new(response.into_body().into_reader()));

    let dest = root.join("testvectors_v1");
    let mut files = 0;
    for entry in archive.entries().map_err(|e| format!("reading the archive: {e}"))? {
        let mut entry = entry.map_err(|e| format!("reading an entry: {e}"))?;
        let path = entry
            .path()
            .map_err(|e| format!("an entry without a path: {e}"))?
            .into_owned();

        // `<wycheproof-<commit>>/testvectors_v1/<name>`: the repository also
        // carries the vector generator and its test data, which this script
        // never reads.
        let mut components = path.components();
        let _top = components.next();
        if components.next() != Some(Component::Normal(OsStr::new("testvectors_v1"))) {
            continue;
        }
        // Regular files only, and nothing that could escape `dest`.
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let mut target = dest.clone();
        let mut inside = true;
        for component in components {
            match component {
                Component::Normal(part) => target.push(part),
                _ => {
                    inside = false;
                    break;
                }
            }
        }
        if !inside || target == dest {
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        entry
            .unpack(&target)
            .map_err(|e| format!("unpacking {}: {e}", target.display()))?;
        files += 1;
    }

    if files == 0 {
        return Err("the archive has no testvectors_v1 files".into());
    }
    Ok(())
}

/// A shallow clone of [`WYCHEPROOF_COMMIT`]: what the build falls back to when
/// the tarball cannot be fetched.
fn git_clone(root: &Path) {
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .current_dir(root)
            .args(args)
            .status()
            .expect("failed to run git; set WYCHEPROOF_DIR to a checkout of C2SP/wycheproof");
        assert!(status.success(), "git {} failed", args.join(" "));
    };
    git(&["init", "-q"]);
    git(&["fetch", "-q", "--depth=1", WYCHEPROOF_URL, WYCHEPROOF_COMMIT]);
    git(&["checkout", "-q", "FETCH_HEAD"]);
}

fn field(v: &Value, name: &str) -> Vec<u8> {
    hex(v[name].as_str().unwrap_or_else(|| panic!("missing field {name}")))
}

/// A byte string field that a test may not carry at all: the invalid cases of
/// a file often drop the fields they got wrong, or leave them empty.
fn opt_field(v: &Value, name: &str) -> Vec<u8> {
    match v[name].as_str() {
        Some(s) => hex(s),
        None => Vec::new(),
    }
}

fn tc_id(t: &Value) -> u64 {
    t["tcId"].as_u64().unwrap()
}

fn key_size(g: &Value) -> u64 {
    g["keySize"].as_u64().unwrap()
}

/// One AEAD suite from a Wycheproof file, keeping the groups `keep` selects,
/// plus the generated `extra` cases.
fn aead_suite(out: &mut Out, w: &Wycheproof, file: &str, suite: &str, keep: impl Fn(&Value) -> bool, extra: &[String]) {
    let mut cases: Vec<String> = w
        .tests(file)
        .iter()
        .filter(|(g, _)| keep(g))
        .map(|(_, t)| {
            let mut f = |n| out.bytes(&field(t, n));
            let (key, nonce, aad, msg, ct, tag) = (f("key"), f("iv"), f("aad"), f("msg"), f("ct"), f("tag"));
            format!(
                "Aead {{ tc_id: {}, key: {key}, nonce: {nonce}, aad: {aad}, msg: {msg}, ct: {ct}, tag: {tag}, result: {} }}",
                tc_id(t),
                expected(t["result"].as_str().unwrap())
            )
        })
        .collect();
    cases.extend_from_slice(extra);
    out.suite(suite, "Aead", cases);
}

/// GCM and CCM: one suite per key size.
fn aead(out: &mut Out, w: &Wycheproof, file: &str, suite: &str, extra: impl Fn(&mut Out, usize) -> Vec<String>) {
    for bits in [128, 256] {
        let extra = extra(out, bits as usize / 8);
        aead_suite(
            out,
            w,
            file,
            &format!("{suite}_{bits}"),
            |g| key_size(g) == bits,
            &extra,
        );
    }
}

/// CBC with PKCS#7 padding: one suite per key size.
fn cbc(out: &mut Out, w: &Wycheproof) {
    for bits in [128, 256] {
        let cases: Vec<String> = w
            .tests("aes_cbc_pkcs5")
            .iter()
            .filter(|(g, _)| key_size(g) == bits)
            .map(|(_, t)| {
                let mut f = |n| out.bytes(&field(t, n));
                let (key, iv, msg, ct) = (f("key"), f("iv"), f("msg"), f("ct"));
                format!(
                    "Cbc {{ tc_id: {}, key: {key}, iv: {iv}, msg: {msg}, ct: {ct}, result: {} }}",
                    tc_id(t),
                    expected(t["result"].as_str().unwrap())
                )
            })
            .collect();
        out.suite(&format!("aes_cbc_{bits}"), "Cbc", cases);
    }
}

/// HMAC and CMAC. CMAC vectors with a key of the wrong size for the suite are
/// kept: rejecting them is what is being tested.
fn mac(out: &mut Out, w: &Wycheproof, file: &str, suite: &str, keep: impl Fn(&Value) -> bool) {
    let cases: Vec<String> = w
        .tests(file)
        .iter()
        .filter(|(g, _)| keep(g))
        .map(|(_, t)| {
            let mut f = |n| out.bytes(&field(t, n));
            let (key, msg, tag) = (f("key"), f("msg"), f("tag"));
            format!(
                "Mac {{ tc_id: {}, key: {key}, msg: {msg}, tag: {tag}, result: {} }}",
                tc_id(t),
                expected(t["result"].as_str().unwrap())
            )
        })
        .collect();
    out.suite(suite, "Mac", cases);
}

fn hkdf(out: &mut Out, w: &Wycheproof, file: &str, suite: &str) {
    let cases: Vec<String> = w
        .tests(file)
        .iter()
        .map(|(_, t)| {
            let mut f = |n| out.bytes(&field(t, n));
            let (ikm, salt, info, okm) = (f("ikm"), f("salt"), f("info"), f("okm"));
            format!(
                "Hkdf {{ tc_id: {}, ikm: {ikm}, salt: {salt}, info: {info}, size: {}, okm: {okm}, result: {} }}",
                tc_id(t),
                t["size"].as_u64().unwrap(),
                expected(t["result"].as_str().unwrap())
            )
        })
        .collect();
    out.suite(suite, "Hkdf", cases);
}

/// ECDH over SEC1 points, and X25519. Both files share the private/public/shared shape.
fn dh(out: &mut Out, w: &Wycheproof, file: &str, suite: &str) {
    let cases: Vec<String> = w
        .tests(file)
        .iter()
        .map(|(_, t)| {
            let mut f = |n| out.bytes(&field(t, n));
            let (private, public, shared) = (f("private"), f("public"), f("shared"));
            format!(
                "Dh {{ tc_id: {}, private: {private}, public: {public}, shared: {shared}, result: {} }}",
                tc_id(t),
                expected(t["result"].as_str().unwrap())
            )
        })
        .collect();
    out.suite(suite, "Dh", cases);
}

/// ECDSA verification. The message is pre-hashed here so the target needs no
/// hash driver to run the suite.
fn ecdsa(out: &mut Out, w: &Wycheproof, file: &str, suite: &str) {
    use sha2::Digest;
    let cases: Vec<String> = w
        .tests(file)
        .iter()
        .map(|(g, t)| {
            let public = hex(g["publicKey"]["uncompressed"].as_str().unwrap());
            let msg = field(t, "msg");
            let digest = match g["sha"].as_str().unwrap() {
                "SHA-224" => sha2::Sha224::digest(&msg).to_vec(),
                "SHA-256" => sha2::Sha256::digest(&msg).to_vec(),
                "SHA-384" => sha2::Sha384::digest(&msg).to_vec(),
                "SHA-512" => sha2::Sha512::digest(&msg).to_vec(),
                other => panic!("unsupported hash {other}"),
            };
            let public = out.bytes(&public);
            let digest = out.bytes(&digest);
            let sig = out.bytes(&field(t, "sig"));
            format!(
                "Ecdsa {{ tc_id: {}, public: {public}, digest: {digest}, sig: {sig}, result: {} }}",
                tc_id(t),
                expected(t["result"].as_str().unwrap())
            )
        })
        .collect();
    out.suite(suite, "Ecdsa", cases);
}

/// EdDSA verification over the raw message.
fn eddsa(out: &mut Out, w: &Wycheproof, file: &str, suite: &str) {
    let cases: Vec<String> = w
        .tests(file)
        .iter()
        .map(|(g, t)| {
            let public = out.bytes(&hex(g["publicKey"]["pk"].as_str().unwrap()));
            let msg = out.bytes(&field(t, "msg"));
            let sig = out.bytes(&field(t, "sig"));
            format!(
                "Eddsa {{ tc_id: {}, public: {public}, msg: {msg}, sig: {sig}, result: {} }}",
                tc_id(t),
                expected(t["result"].as_str().unwrap())
            )
        })
        .collect();
    out.suite(suite, "Eddsa", cases);
}

/// ML-KEM-768 key generation from a seed (Wycheproof `mlkem_768_keygen_seed_test`).
fn kem_keygen(out: &mut Out, w: &Wycheproof) {
    let cases: Vec<String> = w
        .tests("mlkem_768_keygen_seed")
        .iter()
        .map(|(_, t)| {
            let mut f = |n| out.bytes(&field(t, n));
            let (seed, ek, dk) = (f("seed"), f("ek"), f("dk"));
            format!(
                "KemKeyGen {{ tc_id: {}, seed: {seed}, ek: {ek}, dk: {dk}, result: {} }}",
                tc_id(t),
                expected(t["result"].as_str().unwrap())
            )
        })
        .collect();
    out.suite("mlkem_768_keygen", "KemKeyGen", cases);
}

/// ML-KEM-768 encapsulation (Wycheproof `mlkem_768_encaps_test`): `c` and `K`
/// are absent when `ek` must be rejected, and `ek` itself has the wrong length
/// in some of those cases.
fn kem_encaps(out: &mut Out, w: &Wycheproof) {
    let cases: Vec<String> = w
        .tests("mlkem_768_encaps")
        .iter()
        .map(|(_, t)| {
            let mut f = |n| out.bytes(&opt_field(t, n));
            let (m, ek, c, k) = (f("m"), f("ek"), f("c"), f("K"));
            format!(
                "KemEncaps {{ tc_id: {}, m: {m}, ek: {ek}, c: {c}, k: {k}, result: {} }}",
                tc_id(t),
                expected(t["result"].as_str().unwrap())
            )
        })
        .collect();
    out.suite("mlkem_768_encaps", "KemEncaps", cases);
}

/// ML-KEM-768 decapsulation (Wycheproof `mlkem_768_test` and
/// `mlkem_768_semi_expanded_decaps_test`): the key is derived from `seed` in
/// one file and given expanded as `dk` in the other, so one of the two fields
/// is empty in every case. Malformed seeds, keys and ciphertexts must be
/// rejected.
fn kem_decaps(out: &mut Out, w: &Wycheproof, file: &str, suite: &str) {
    let cases: Vec<String> = w
        .tests(file)
        .iter()
        .map(|(_, t)| {
            let mut f = |n| out.bytes(&opt_field(t, n));
            let (seed, dk, ek, c, k) = (f("seed"), f("dk"), f("ek"), f("c"), f("K"));
            format!(
                "KemDecaps {{ tc_id: {}, seed: {seed}, dk: {dk}, ek: {ek}, c: {c}, k: {k}, result: {} }}",
                tc_id(t),
                expected(t["result"].as_str().unwrap())
            )
        })
        .collect();
    out.suite(suite, "KemDecaps", cases);
}

/// ML-DSA-65 signing (Wycheproof `mldsa_65_sign_seed_test`): the group holds
/// the key as its seed, and the verifying key when the seed is well formed.
/// The `Internal` cases carry `mu` and no `msg`.
///
/// `mldsa_65_sign_noseed_test` is left out: its keys are in the expanded
/// FIPS 204 encoding, which the API does not take.
fn dsa_sign(out: &mut Out, w: &Wycheproof) {
    let cases: Vec<String> = w
        .tests("mldsa_65_sign_seed")
        .iter()
        .map(|(g, t)| {
            let (seed, pk) = (
                out.bytes(&opt_field(g, "privateSeed")),
                out.bytes(&opt_field(g, "publicKey")),
            );
            let msg = match t["msg"].as_str() {
                Some(m) => format!("Some({})", out.bytes(&hex(m))),
                None => "None".into(),
            };
            let mut f = |n| out.bytes(&opt_field(t, n));
            let (ctx, mu, rnd, sig) = (f("ctx"), f("mu"), f("rnd"), f("sig"));
            format!(
                "DsaSign {{ tc_id: {}, seed: {seed}, pk: {pk}, msg: {msg}, ctx: {ctx}, mu: {mu}, rnd: {rnd}, sig: {sig}, result: {} }}",
                tc_id(t),
                expected(t["result"].as_str().unwrap())
            )
        })
        .collect();
    out.suite("mldsa_65_sign_seed", "DsaSign", cases);
}

/// ML-DSA-65 verification (Wycheproof `mldsa_65_verify_test`).
fn dsa_verify(out: &mut Out, w: &Wycheproof) {
    let cases: Vec<String> = w
        .tests("mldsa_65_verify")
        .iter()
        .map(|(g, t)| {
            let pk = out.bytes(&opt_field(g, "publicKey"));
            let mut f = |n| out.bytes(&opt_field(t, n));
            let (msg, ctx, sig) = (f("msg"), f("ctx"), f("sig"));
            format!(
                "DsaVerify {{ tc_id: {}, pk: {pk}, msg: {msg}, ctx: {ctx}, sig: {sig}, result: {} }}",
                tc_id(t),
                expected(t["result"].as_str().unwrap())
            )
        })
        .collect();
    out.suite("mldsa_65_verify", "DsaVerify", cases);
}

// =============================================================================
// Generated vectors
// =============================================================================

/// The fixed message every generated vector is computed over (a prefix of it).
const MSG_LEN: usize = 2048;

fn message() -> Vec<u8> {
    let mut x: u32 = 0x1234_5678;
    (0..MSG_LEN)
        .map(|_| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (x >> 16) as u8
        })
        .collect()
}

/// Deterministic bytes for keys and IVs.
fn pattern(seed: u8, len: usize) -> Vec<u8> {
    let mut x = seed;
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(31).wrapping_add(7);
            x
        })
        .collect()
}

/// Message lengths around the block boundaries of every hash, plus long ones.
const DIGEST_LENS: &[usize] = &[
    0, 1, 2, 3, 4, 7, 8, 15, 16, 31, 32, 33, 54, 55, 56, 57, 63, 64, 65, 100, 111, 112, 113, 119, 120, 121, 127, 128,
    129, 255, 256, 257, 511, 512, 513, 1000, 1023, 1024, 1025, 2047, 2048,
];

fn digests(out: &mut Out, msg: &[u8]) {
    use sha2::Digest;
    macro_rules! suite {
        ($name:literal, $ty:ty) => {{
            let cases: Vec<String> = DIGEST_LENS
                .iter()
                .map(|&len| {
                    let d = <$ty>::digest(&msg[..len]).to_vec();
                    format!("Digest {{ len: {len}, digest: {} }}", out.bytes(&d))
                })
                .collect();
            out.suite($name, "Digest", cases);
        }};
    }
    suite!("md5", md5::Md5);
    suite!("sha1", sha1::Sha1);
    suite!("sha224", sha2::Sha224);
    suite!("sha256", sha2::Sha256);
    suite!("sha384", sha2::Sha384);
    suite!("sha512", sha2::Sha512);
    suite!("sha512_224", sha2::Sha512_224);
    suite!("sha512_256", sha2::Sha512_256);
    suite!("sha3_224", sha3::Sha3_224);
    suite!("sha3_256", sha3::Sha3_256);
    suite!("sha3_384", sha3::Sha3_384);
    suite!("sha3_512", sha3::Sha3_512);
}

/// SHAKE128 and SHAKE256: the output of each prefix of the message, squeezed
/// to 256 bytes so that it crosses the sponge rate of both (168 and 136).
fn shake(out: &mut Out, msg: &[u8]) {
    use sha3::digest::{ExtendableOutput, Update};
    const OUT_LEN: usize = 256;
    macro_rules! suite {
        ($name:literal, $ty:ty) => {{
            let cases: Vec<String> = DIGEST_LENS
                .iter()
                .map(|&len| {
                    let mut x = <$ty>::default();
                    x.update(&msg[..len]);
                    let mut buf = vec![0u8; OUT_LEN];
                    x.finalize_xof_into(&mut buf);
                    format!("Digest {{ len: {len}, digest: {} }}", out.bytes(&buf))
                })
                .collect();
            out.suite($name, "Digest", cases);
        }};
    }
    suite!("shake128", sha3::Shake128);
    suite!("shake256", sha3::Shake256);
}

fn aes_ecb_ctr(out: &mut Out, msg: &[u8]) {
    use cipher::{BlockCipherEncrypt, KeyInit, KeyIvInit, StreamCipher};

    // ECB: the first kilobyte of the message under a few keys.
    macro_rules! ecb {
        ($name:literal, $ty:ty, $key_len:literal) => {{
            let cases: Vec<String> = (0..3u8)
                .map(|i| {
                    let key = pattern(0x10 + i, $key_len);
                    let pt = &msg[..1024];
                    let mut ct = pt.to_vec();
                    let aes = <$ty>::new(key.as_slice().try_into().unwrap());
                    for block in ct.chunks_exact_mut(16) {
                        aes.encrypt_block(block.try_into().unwrap());
                    }
                    format!(
                        "Ecb {{ key: {}, pt_len: 1024, ct: {} }}",
                        out.bytes(&key),
                        out.bytes(&ct)
                    )
                })
                .collect();
            out.suite($name, "Ecb", cases);
        }};
    }
    ecb!("aes_ecb_128", aes::Aes128, 16);
    ecb!("aes_ecb_256", aes::Aes256, 32);

    // CTR: initial counters that make the counter wrap at 32, 64 and 128 bits
    // within the message, which is where implementations differ.
    let ivs: [[u8; 16]; 5] = [
        pattern(0x20, 16).try_into().unwrap(),
        [0; 16],
        {
            let mut iv = pattern(0x21, 16);
            iv[12..].copy_from_slice(&[0xff, 0xff, 0xff, 0xf0]);
            iv.try_into().unwrap()
        },
        {
            let mut iv = pattern(0x22, 16);
            iv[8..].copy_from_slice(&[0xff; 8]);
            iv[15] = 0xf0;
            iv.try_into().unwrap()
        },
        {
            let mut iv = [0xff; 16];
            iv[15] = 0xf0;
            iv
        },
    ];
    macro_rules! ctr {
        ($name:literal, $ty:ty, $key_len:literal) => {{
            let cases: Vec<String> = ivs
                .iter()
                .enumerate()
                .map(|(i, iv)| {
                    let key = pattern(0x30 + i as u8, $key_len);
                    let pt_len = 1000;
                    let mut ct = msg[..pt_len].to_vec();
                    let mut c = <ctr::Ctr128BE<$ty>>::new(key.as_slice().try_into().unwrap(), iv.into());
                    c.apply_keystream(&mut ct);
                    format!(
                        "Ctr {{ key: {}, iv: {}, pt_len: {pt_len}, ct: {} }}",
                        out.bytes(&key),
                        out.bytes(iv),
                        out.bytes(&ct)
                    )
                })
                .collect();
            out.suite($name, "Ctr", cases);
        }};
    }
    ctr!("aes_ctr_128", aes::Aes128, 16);
    ctr!("aes_ctr_256", aes::Aes256, 32);
}

/// The ChaCha block function (RFC 8439 section 2.3) with `rounds` rounds: the
/// `chacha20` crate refuses to step its counter past the 32-bit wrap, which is
/// exactly the case worth testing, so the keystream blocks are computed here
/// and only checked against the crate where it can.
fn chacha_block(rounds: usize, key: &[u8; 32], nonce: &[u8; 12], counter: u32) -> [u8; 64] {
    let mut state = [0u32; 16];
    state[..4].copy_from_slice(&[0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574]);
    for (i, w) in key.chunks_exact(4).enumerate() {
        state[4 + i] = u32::from_le_bytes(w.try_into().unwrap());
    }
    state[12] = counter;
    for (i, w) in nonce.chunks_exact(4).enumerate() {
        state[13 + i] = u32::from_le_bytes(w.try_into().unwrap());
    }
    let mut x = state;
    let qr = |x: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize| {
        x[a] = x[a].wrapping_add(x[b]);
        x[d] = (x[d] ^ x[a]).rotate_left(16);
        x[c] = x[c].wrapping_add(x[d]);
        x[b] = (x[b] ^ x[c]).rotate_left(12);
        x[a] = x[a].wrapping_add(x[b]);
        x[d] = (x[d] ^ x[a]).rotate_left(8);
        x[c] = x[c].wrapping_add(x[d]);
        x[b] = (x[b] ^ x[c]).rotate_left(7);
    };
    for _ in 0..rounds / 2 {
        qr(&mut x, 0, 4, 8, 12);
        qr(&mut x, 1, 5, 9, 13);
        qr(&mut x, 2, 6, 10, 14);
        qr(&mut x, 3, 7, 11, 15);
        qr(&mut x, 0, 5, 10, 15);
        qr(&mut x, 1, 6, 11, 12);
        qr(&mut x, 2, 7, 8, 13);
        qr(&mut x, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        out[4 * i..4 * i + 4].copy_from_slice(&x[i].wrapping_add(state[i]).to_le_bytes());
    }
    out
}

/// ChaCha keystreams with `rounds` rounds, starting at block counters that
/// make the 32-bit counter wrap within the message.
fn chacha(out: &mut Out, msg: &[u8], rounds: usize) {
    use cipher::{KeyIvInit, StreamCipher, StreamCipherSeek};
    let cases: Vec<String> = [
        (0u32, 1usize),
        (0, 64),
        (1, 65),
        (7, 200),
        (0, 1000),
        (0, MSG_LEN),
        (0xffff_fffd, 128),
        (0xffff_fffe, 200),
        (0xffff_ffff, 64),
    ]
    .iter()
    .enumerate()
    .map(|(i, &(counter, pt_len))| {
        let key: [u8; 32] = pattern(0x90 + i as u8, 32).try_into().unwrap();
        let nonce: [u8; 12] = pattern(0xa0 + i as u8, 12).try_into().unwrap();
        let mut ct = msg[..pt_len].to_vec();
        for (b, block) in ct.chunks_mut(64).enumerate() {
            let ks = chacha_block(rounds, &key, &nonce, counter.wrapping_add(b as u32));
            for (c, k) in block.iter_mut().zip(ks) {
                *c ^= k;
            }
        }
        if u64::from(counter) * 64 + pt_len as u64 <= u64::from(u32::MAX) * 64 {
            let mut reference = msg[..pt_len].to_vec();
            let mut c: Box<dyn StreamCipher> = match rounds {
                8 => {
                    let mut c = chacha20::ChaCha8::new((&key).into(), (&nonce).into());
                    c.seek(u64::from(counter) * 64);
                    Box::new(c)
                }
                12 => {
                    let mut c = chacha20::ChaCha12::new((&key).into(), (&nonce).into());
                    c.seek(u64::from(counter) * 64);
                    Box::new(c)
                }
                20 => {
                    let mut c = chacha20::ChaCha20::new((&key).into(), (&nonce).into());
                    c.seek(u64::from(counter) * 64);
                    Box::new(c)
                }
                _ => unreachable!(),
            };
            c.apply_keystream(&mut reference);
            assert_eq!(
                ct, reference,
                "chacha{rounds} block function disagrees with the chacha20 crate"
            );
        }
        format!(
            "ChaCha {{ key: {}, nonce: {}, counter: {counter:#x}, pt_len: {pt_len}, ct: {} }}",
            out.bytes(&key),
            out.bytes(&nonce),
            out.bytes(&ct)
        )
    })
    .collect();
    out.suite(&format!("chacha{rounds}"), "ChaCha", cases);
}

/// ChaCha-Poly1305 with a reduced-round ChaCha, with the `chacha20poly1305`
/// crate: Wycheproof only covers the 20-round version. AAD and message lengths
/// around the 16-byte Poly1305 block and the 64-byte ChaCha block, one case
/// with a tampered tag, one with tampered ciphertext.
fn chacha_poly1305(out: &mut Out, msg: &[u8], rounds: usize) {
    use aead::{Aead, KeyInit, Payload};
    let cases: Vec<String> = [
        (0usize, 0usize),
        (0, 1),
        (1, 0),
        (16, 16),
        (15, 17),
        (17, 63),
        (32, 64),
        (100, 65),
        (7, 200),
        (0, 1000),
        (300, 1024),
    ]
    .iter()
    .enumerate()
    .flat_map(|(i, &(aad_len, msg_len))| {
        let key: [u8; 32] = pattern(0xc0 + i as u8, 32).try_into().unwrap();
        let nonce: [u8; 12] = pattern(0xd0 + i as u8, 12).try_into().unwrap();
        let aad = pattern(0xe0 + i as u8, aad_len);
        let pt = &msg[..msg_len];
        let payload = Payload { msg: pt, aad: &aad };
        let ct_tag = match rounds {
            8 => chacha20poly1305::ChaCha8Poly1305::new((&key).into()).encrypt((&nonce).into(), payload),
            12 => chacha20poly1305::ChaCha12Poly1305::new((&key).into()).encrypt((&nonce).into(), payload),
            _ => unreachable!(),
        }
        .unwrap();
        let (ct, tag) = ct_tag.split_at(msg_len);
        let mut bad_tag = tag.to_vec();
        bad_tag[0] ^= 1;
        let mut bad_ct = ct.to_vec();
        if let Some(b) = bad_ct.first_mut() {
            *b ^= 1;
        }
        let mut case = |tc_id: usize, ct: &[u8], tag: &[u8], result: &str| {
            format!(
                "Aead {{ tc_id: {tc_id}, key: {}, nonce: {}, aad: {}, msg: {}, ct: {}, tag: {}, result: {result} }}",
                out.bytes(&key),
                out.bytes(&nonce),
                out.bytes(&aad),
                out.bytes(pt),
                out.bytes(ct),
                out.bytes(tag),
            )
        };
        let mut v = vec![
            case(3 * i + 1, ct, tag, "Expected::Valid"),
            case(3 * i + 2, ct, &bad_tag, "Expected::Invalid"),
        ];
        if msg_len > 0 {
            v.push(case(3 * i + 3, &bad_ct, tag, "Expected::Invalid"));
        }
        v
    })
    .collect();
    out.suite(&format!("chacha{rounds}_poly1305"), "Aead", cases);
}

/// Length of [`long_aad`]: past `0xFEFF`, where CCM switches to a 6-byte
/// encoding of the AAD length.
const LONG_AAD_LEN: usize = 0xff00 + 5;

fn long_aad() -> Vec<u8> {
    pattern(0xb0, LONG_AAD_LEN)
}

/// CCM (NIST SP 800-38C) with the `aes` crate, for the cases Wycheproof lacks.
fn ccm(key: &[u8], nonce: &[u8], aad: &[u8], msg: &[u8], tag_len: usize) -> (Vec<u8>, Vec<u8>) {
    use cipher::{BlockCipherEncrypt, KeyInit};
    let enc: Box<dyn Fn(&mut [u8; 16])> = match key.len() {
        16 => {
            let aes = aes::Aes128::new(<&[u8; 16]>::try_from(key).unwrap().into());
            Box::new(move |b: &mut [u8; 16]| aes.encrypt_block(b.into()))
        }
        32 => {
            let aes = aes::Aes256::new(<&[u8; 32]>::try_from(key).unwrap().into());
            Box::new(move |b: &mut [u8; 16]| aes.encrypt_block(b.into()))
        }
        _ => unreachable!(),
    };
    let q = 15 - nonce.len();
    assert!(
        aad.len() < 0xff00 + 0x1_0000,
        "the long AAD encoding is not implemented"
    );

    // B0 and the AAD length header, then the CBC-MAC.
    let mut b0 = [0u8; 16];
    b0[0] = (if aad.is_empty() { 0 } else { 0x40 }) | (((tag_len - 2) / 2) as u8) << 3 | (q - 1) as u8;
    b0[1..1 + nonce.len()].copy_from_slice(nonce);
    b0[16 - q..].copy_from_slice(&(msg.len() as u64).to_be_bytes()[8 - q..]);
    let mut auth = b0.to_vec();
    if !aad.is_empty() {
        if aad.len() < 0xff00 {
            auth.extend_from_slice(&(aad.len() as u16).to_be_bytes());
        } else {
            auth.extend_from_slice(&[0xff, 0xfe]);
            auth.extend_from_slice(&(aad.len() as u32).to_be_bytes());
        }
        auth.extend_from_slice(aad);
        auth.resize(auth.len().div_ceil(16) * 16, 0);
    }
    auth.extend_from_slice(msg);
    auth.resize(auth.len().div_ceil(16) * 16, 0);
    let mut mac = [0u8; 16];
    for block in auth.chunks_exact(16) {
        for (m, b) in mac.iter_mut().zip(block) {
            *m ^= b;
        }
        enc(&mut mac);
    }

    // CTR: block 0 encrypts the tag, blocks 1.. the message.
    let mut ctr = [0u8; 16];
    ctr[0] = (q - 1) as u8;
    ctr[1..1 + nonce.len()].copy_from_slice(nonce);
    let keystream = |i: u64| {
        let mut b = ctr;
        let n = i.to_be_bytes();
        b[16 - q..].copy_from_slice(&n[8 - q..]);
        enc(&mut b);
        b
    };
    let s0 = keystream(0);
    let tag: Vec<u8> = mac.iter().zip(s0).map(|(m, s)| m ^ s).take(tag_len).collect();
    let mut ct = msg.to_vec();
    for (i, block) in ct.chunks_mut(16).enumerate() {
        let s = keystream(i as u64 + 1);
        for (c, s) in block.iter_mut().zip(s) {
            *c ^= s;
        }
    }
    (ct, tag)
}

/// Extra CCM cases: an AAD longer than `0xFEFF` bytes, which changes the
/// encoding of its length. The AAD is the shared `LONG_AAD` static. Numbered
/// from 100000 so they cannot collide with Wycheproof.
fn ccm_long_aad(out: &mut Out, key_len: usize, msg: &[u8]) -> Vec<String> {
    let aad = long_aad();
    [(13usize, 16usize, 100usize), (7, 8, 33)]
        .iter()
        .enumerate()
        .map(|(i, &(nonce_len, tag_len, msg_len))| {
            let key = pattern(0xc0 + i as u8, key_len);
            let nonce = pattern(0xd0 + i as u8, nonce_len);
            let msg = &msg[..msg_len];
            let (ct, tag) = ccm(&key, &nonce, &aad, msg, tag_len);
            format!(
                "Aead {{ tc_id: {}, key: {}, nonce: {}, aad: LONG_AAD, msg: {}, ct: {}, tag: {}, result: Expected::Valid }}",
                100_000 + i,
                out.bytes(&key),
                out.bytes(&nonce),
                out.bytes(msg),
                out.bytes(&ct),
                out.bytes(&tag)
            )
        })
        .collect()
}

/// An unsigned integer of any size, for the reference computations below.
///
/// crypto-bigint's `BoxedUint` has a fixed precision per value and wants operands
/// of matching precision, so every operation resizes its inputs as needed and
/// trims its result to the limbs it uses.
#[derive(Clone, Debug)]
struct BigUint(BoxedUint);

impl BigUint {
    fn new(x: BoxedUint) -> Self {
        let bits = x.bit_width_vartime().max(1);
        Self(x.resize(bits))
    }

    fn from_bytes_be(bytes: &[u8]) -> Self {
        Self::new(BoxedUint::from_be_slice_vartime(bytes))
    }

    fn to_bytes_be(&self) -> Vec<u8> {
        self.0.to_be_bytes_trimmed_vartime().into()
    }

    fn bits(&self) -> usize {
        self.0.bit_width_vartime() as usize
    }

    fn bit(&self, i: usize) -> bool {
        self.0.bit_vartime(i as u32)
    }

    /// Both operands, at the same precision.
    fn pair(&self, other: &Self) -> (BoxedUint, BoxedUint) {
        let bits = self.0.bits_precision().max(other.0.bits_precision());
        ((&self.0).resize(bits), (&other.0).resize(bits))
    }

    /// `self^e mod m`, for an odd `m`.
    fn modpow(&self, e: &Self, m: &Self) -> Self {
        let base = (self % m).0.resize(m.0.bits_precision());
        Self::new(base.pow_mod(&e.0, &m.0.to_odd().unwrap()))
    }

    /// `self⁻¹ mod m`, for an odd `m`.
    fn mod_inverse(&self, m: &Self) -> Self {
        let x = (self % m).0.resize(m.0.bits_precision());
        Self::new(x.invert_odd_mod_vartime(&m.0.to_odd().unwrap()).unwrap())
    }
}

impl From<u8> for BigUint {
    fn from(x: u8) -> Self {
        Self::new(BoxedUint::from(x))
    }
}

impl Default for BigUint {
    fn default() -> Self {
        Self::from(0)
    }
}

impl PartialEq for BigUint {
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = self.pair(other);
        a == b
    }
}

impl std::ops::Shr<usize> for BigUint {
    type Output = Self;
    fn shr(self, n: usize) -> Self {
        Self::new(self.0.wrapping_shr_vartime(n as u32))
    }
}

/// `impl $trait` for every combination of owned and borrowed operands.
macro_rules! big_uint_op {
    ($trait:ident, $method:ident, |$a:ident, $b:ident| $body:expr) => {
        impl std::ops::$trait<&BigUint> for &BigUint {
            type Output = BigUint;
            fn $method(self, rhs: &BigUint) -> BigUint {
                let ($a, $b) = (self, rhs);
                $body
            }
        }
        impl std::ops::$trait<BigUint> for &BigUint {
            type Output = BigUint;
            fn $method(self, rhs: BigUint) -> BigUint {
                self.$method(&rhs)
            }
        }
        impl std::ops::$trait<&BigUint> for BigUint {
            type Output = BigUint;
            fn $method(self, rhs: &BigUint) -> BigUint {
                (&self).$method(rhs)
            }
        }
        impl std::ops::$trait<BigUint> for BigUint {
            type Output = BigUint;
            fn $method(self, rhs: BigUint) -> BigUint {
                (&self).$method(&rhs)
            }
        }
    };
}

big_uint_op!(Add, add, |a, b| BigUint::new(a.0.concatenating_add(&b.0)));
big_uint_op!(Mul, mul, |a, b| BigUint::new(a.0.concatenating_mul(&b.0)));
big_uint_op!(Rem, rem, |a, b| BigUint::new(
    a.0.rem_vartime(b.0.as_nz_vartime().expect("division by zero"))
));
big_uint_op!(Sub, sub, |a, b| {
    let (a, b) = a.pair(b);
    let (r, borrow) = a.underflowing_sub(&b);
    assert!(!borrow.to_bool(), "subtraction underflow");
    BigUint::new(r)
});

/// Raw RSA under the private keys of the Wycheproof PKCS#1 files, one suite per
/// key size.
fn rsa(out: &mut Out, w: &Wycheproof) {
    for bits in [2048usize, 3072, 4096] {
        let file = w.load(&format!("rsa_pkcs1_{bits}"));
        let key = &file["testGroups"][0]["privateKey"];
        let int = |name: &str| BigUint::from_bytes_be(&hex(key[name].as_str().unwrap()));
        let n = int("modulus");
        let e = int("publicExponent");
        let d = int("privateExponent");
        let (p, q) = (int("prime1"), int("prime2"));
        let (dp, dq, qinv) = (int("exponent1"), int("exponent2"), int("coefficient"));
        let size = bits / 8;
        assert_eq!(n.bits(), bits);
        assert_eq!(&p * &q, n);
        let fixed = |x: &BigUint, len: usize| -> Vec<u8> {
            let b = x.to_bytes_be();
            assert!(b.len() <= len);
            let mut v = vec![0u8; len - b.len()];
            v.extend_from_slice(&b);
            v
        };
        let cases: Vec<String> = (0..2u8)
            .map(|i| {
                let m = BigUint::from_bytes_be(&pattern(0xe0 + i, size)) % &n;
                let c = m.modpow(&e, &n);
                assert_eq!(c.modpow(&d, &n), m);
                format!(
                    "Rsa {{ n: {}, e: {}, d: {}, p: {}, q: {}, dp: {}, dq: {}, qinv: {}, m: {}, c: {} }}",
                    out.bytes(&fixed(&n, size)),
                    out.bytes(&e.to_bytes_be()),
                    out.bytes(&fixed(&d, size)),
                    out.bytes(&fixed(&p, size / 2)),
                    out.bytes(&fixed(&q, size / 2)),
                    out.bytes(&fixed(&dp, size / 2)),
                    out.bytes(&fixed(&dq, size / 2)),
                    out.bytes(&fixed(&qinv, size / 2)),
                    out.bytes(&fixed(&m, size)),
                    out.bytes(&fixed(&c, size)),
                )
            })
            .collect();
        out.suite(&format!("rsa_{bits}"), "Rsa", cases);
    }
}

/// A short Weierstrass curve `y² = x³ + a·x + b` over `GF(p)`, with generic
/// (slow, non-constant-time) arithmetic: it computes reference values only.
struct Weierstrass {
    name: &'static str,
    p: BigUint,
    a: BigUint,
    b: BigUint,
    g: (BigUint, BigUint),
    n: BigUint,
    /// Size of a coordinate or scalar, in bytes.
    size: usize,
}

type Affine = Option<(BigUint, BigUint)>;

impl Weierstrass {
    fn new(name: &'static str, p: &str, a: &str, b: &str, gx: &str, gy: &str, n: &str) -> Self {
        let int = |s: &str| BigUint::from_bytes_be(&hex(s));
        let c = Self {
            name,
            p: int(p),
            a: int(a),
            b: int(b),
            g: (int(gx), int(gy)),
            n: int(n),
            size: hex(p).len(),
        };
        // The parameters are typed in by hand: check that they agree with each other.
        let (gx, gy) = &c.g;
        let lhs = (gy * gy) % &c.p;
        let rhs = (gx * gx * gx + &c.a * gx + &c.b) % &c.p;
        assert_eq!(lhs, rhs, "{name}: generator not on curve");
        assert!(c.mul(&c.n, &Some(c.g.clone())).is_none(), "{name}: order wrong");
        c
    }

    fn inv(x: &BigUint, m: &BigUint) -> BigUint {
        x.mod_inverse(m)
    }

    fn add(&self, p: &Affine, q: &Affine) -> Affine {
        let (Some((x1, y1)), Some((x2, y2))) = (p, q) else {
            return p.clone().or_else(|| q.clone());
        };
        let m = &self.p;
        let lambda = if x1 == x2 {
            if (y1 + y2) % m == BigUint::default() {
                return None;
            }
            let num = (BigUint::from(3u8) * x1 * x1 + &self.a) % m;
            let den = Self::inv(&((BigUint::from(2u8) * y1) % m), m);
            (num * den) % m
        } else {
            let num = (y2 + m - y1) % m;
            let den = Self::inv(&((x2 + m - x1) % m), m);
            (num * den) % m
        };
        let x3 = (&lambda * &lambda + m + m - x1 - x2) % m;
        let y3 = (lambda * ((x1 + m - &x3) % m) + m - y1) % m;
        Some((x3, y3))
    }

    fn mul(&self, k: &BigUint, p: &Affine) -> Affine {
        let mut r: Affine = None;
        let mut q = p.clone();
        for i in 0..k.bits() {
            if k.bit(i) {
                r = self.add(&r, &q);
            }
            q = self.add(&q, &q);
        }
        r
    }

    fn scalar_bytes(&self, s: &BigUint) -> Vec<u8> {
        let b = s.to_bytes_be();
        let mut v = vec![0u8; self.size - b.len()];
        v.extend_from_slice(&b);
        v
    }

    /// Uncompressed SEC1.
    fn point_bytes(&self, p: &Affine) -> Vec<u8> {
        let (x, y) = p.as_ref().expect("point at infinity");
        let mut v = vec![4u8];
        v.extend_from_slice(&self.scalar_bytes(x));
        v.extend_from_slice(&self.scalar_bytes(y));
        v
    }

    /// A scalar in `1..n` from `seed`.
    fn scalar(&self, seed: u8) -> BigUint {
        BigUint::from_bytes_be(&pattern(seed, self.size)) % (&self.n - BigUint::from(1u8)) + BigUint::from(1u8)
    }

    /// The leftmost `bits(n)` bits of `digest`, as an integer (FIPS 186-4).
    fn truncate(&self, digest: &[u8]) -> BigUint {
        let z = BigUint::from_bytes_be(digest);
        let extra = (digest.len() * 8).saturating_sub(self.n.bits());
        z >> extra
    }
}

/// Known answers on every curve the hardware drivers support: key pairs, a
/// shared point, and a signature with a fixed nonce over digests of
/// various lengths.
fn ec_kat(out: &mut Out, msg: &[u8]) {
    use sha2::Digest;

    let curves = [
        Weierstrass::new(
            "p192",
            "fffffffffffffffffffffffffffffffeffffffffffffffff",
            "fffffffffffffffffffffffffffffffefffffffffffffffc",
            "64210519e59c80e70fa7e9ab72243049feb8deecc146b9b1",
            "188da80eb03090f67cbf20eb43a18800f4ff0afd82ff1012",
            "07192b95ffc8da78631011ed6b24cdd573f977a11e794811",
            "ffffffffffffffffffffffff99def836146bc9b1b4d22831",
        ),
        Weierstrass::new(
            "p224",
            "ffffffffffffffffffffffffffffffff000000000000000000000001",
            "fffffffffffffffffffffffffffffffefffffffffffffffffffffffe",
            "b4050a850c04b3abf54132565044b0b7d7bfd8ba270b39432355ffb4",
            "b70e0cbd6bb4bf7f321390b94a03c1d356c21122343280d6115c1d21",
            "bd376388b5f723fb4c22dfe6cd4375a05a07476444d5819985007e34",
            "ffffffffffffffffffffffffffff16a2e0b8f03e13dd29455c5c2a3d",
        ),
        Weierstrass::new(
            "p256",
            "ffffffff00000001000000000000000000000000ffffffffffffffffffffffff",
            "ffffffff00000001000000000000000000000000fffffffffffffffffffffffc",
            "5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604b",
            "6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296",
            "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5",
            "ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551",
        ),
        Weierstrass::new(
            "p384",
            "fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffff0000000000000000ffffffff",
            "fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffff0000000000000000fffffffc",
            "b3312fa7e23ee7e4988e056be3f82d19181d9c6efe8141120314088f5013875ac656398d8a2ed19d2a85c8edd3ec2aef",
            "aa87ca22be8b05378eb1c71ef320ad746e1d3b628ba79b9859f741e082542a385502f25dbf55296c3a545e3872760ab7",
            "3617de4a96262c6f5d9e98bf9292dc29f8f41dbd289a147ce9da3113b5f0b8c00a60b1ce1d7e819d7a431d7c90ea0e5f",
            "ffffffffffffffffffffffffffffffffffffffffffffffffc7634d81f4372ddf581a0db248b0a77aecec196accc52973",
        ),
        Weierstrass::new(
            "p521",
            "01ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
            "01fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffc",
            "0051953eb9618e1c9a1f929a21a0b68540eea2da725b99b315f3b8b489918ef109e156193951ec7e937b1652c0bd3bb1bf073573df883d2c34f1ef451fd46b503f00",
            "00c6858e06b70404e9cd9e3ecb662395b4429c648139053fb521f828af606b4d3dbaa14b5e77efe75928fe1dc127a2ffa8de3348b3c1856a429bf97e7e31c2e5bd66",
            "011839296a789a3bc0045c8a5fb42c7d1bd998f54449579b446817afbd17273e662c97ee72995ef42640c550b9013fad0761353c7086a272c24088be94769fd16650",
            "01fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffa51868783bf2f966b7fcc0148f709a5d03bb5c9b8899c47aebb6fb71e91386409",
        ),
        Weierstrass::new(
            "secp256k1",
            "fffffffffffffffffffffffffffffffffffffffffffffffffffffffefffffc2f",
            "0000000000000000000000000000000000000000000000000000000000000000",
            "0000000000000000000000000000000000000000000000000000000000000007",
            "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
            "483ada7726a3c4655da4fbfc0e1108a8fd17b448a68554199c47d08ffb10d4b8",
            "fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141",
        ),
    ];

    for (ci, c) in curves.iter().enumerate() {
        let one = BigUint::from(1u8);
        let g: Affine = Some(c.g.clone());
        // Digests: a SHA-256 (32 bytes), one the size of the curve, a SHA-512
        // (64 bytes, longer than every order) and a SHA-1 (20 bytes, shorter).
        let digests: [Vec<u8>; 4] = [
            sha2::Sha256::digest(&msg[..100]).to_vec(),
            pattern(0xf0 + ci as u8, c.size),
            sha2::Sha512::digest(&msg[..200]).to_vec(),
            sha1::Sha1::digest(&msg[..300]).to_vec(),
        ];
        let cases: Vec<String> = (0..4usize)
            .map(|i| {
                let seed = |k: u8| 0x10 * ci as u8 + 4 * i as u8 + k;
                let d = match i {
                    0 => one.clone(),
                    3 => &c.n - &one,
                    _ => c.scalar(seed(0)),
                };
                let d2 = c.scalar(seed(1));
                let k = c.scalar(seed(2));
                let q = c.mul(&d, &g);
                let q2 = c.mul(&d2, &g);
                let shared = c.mul(&d, &q2);
                assert_eq!(shared, c.mul(&d2, &q), "{}: key agreement", c.name);

                // ECDSA (FIPS 186-4 section 6.4.1).
                let digest = &digests[i];
                let z = c.truncate(digest) % &c.n;
                let (rx, _) = c.mul(&k, &g).unwrap();
                let r = rx % &c.n;
                let s = (Weierstrass::inv(&k, &c.n) * ((&z + &r * &d) % &c.n)) % &c.n;
                assert!(r != BigUint::default() && s != BigUint::default());
                // Check it verifies: (z s⁻¹) G + (r s⁻¹) Q has x = r.
                let s_inv = Weierstrass::inv(&s, &c.n);
                let u1 = (&z * &s_inv) % &c.n;
                let u2 = (&r * &s_inv) % &c.n;
                let (vx, _) = c.add(&c.mul(&u1, &g), &c.mul(&u2, &q)).unwrap();
                assert_eq!(vx % &c.n, r, "{}: signature does not verify", c.name);

                let mut sig = c.scalar_bytes(&r);
                sig.extend_from_slice(&c.scalar_bytes(&s));
                format!(
                    "EcKat {{ private: {}, public: {}, private2: {}, public2: {}, shared: {}, k: {}, digest: {}, sig: {} }}",
                    out.bytes(&c.scalar_bytes(&d)),
                    out.bytes(&c.point_bytes(&q)),
                    out.bytes(&c.scalar_bytes(&d2)),
                    out.bytes(&c.point_bytes(&q2)),
                    out.bytes(&c.point_bytes(&shared)),
                    out.bytes(&c.scalar_bytes(&k)),
                    out.bytes(digest),
                    out.bytes(&sig),
                )
            })
            .collect();
        out.suite(&format!("{}_kat", c.name), "EcKat", cases);
    }

    // The generic arithmetic against an independent implementation.
    {
        use elliptic_curve::sec1::ToSec1Point;
        let c = &curves[2];
        let d = c.scalar(0x77);
        let reference = p256::ProjectivePoint::GENERATOR
            * Option::<p256::Scalar>::from(<p256::Scalar as elliptic_curve::ff::PrimeField>::from_repr(
                c.scalar_bytes(&d).as_slice().try_into().unwrap(),
            ))
            .unwrap();
        let reference = p256::AffinePoint::from(reference).to_sec1_point(false);
        assert_eq!(c.point_bytes(&c.mul(&d, &Some(c.g.clone()))), reference.as_bytes());
    }
}

/// Curve arithmetic: scalar field operations and point operations on random
/// inputs, plus the edge cases around the group order.
fn ec_arith(out: &mut Out) {
    macro_rules! curve {
        ($name:literal, $curve:ident, $n:literal) => {{
            use elliptic_curve::ff::PrimeField;
            use elliptic_curve::group::Group;
            use elliptic_curve::sec1::ToSec1Point;
            use $curve::{AffinePoint, ProjectivePoint, Scalar};

            let scalar_bytes = |s: &Scalar| -> Vec<u8> { s.to_repr().to_vec() };
            let point_bytes = |p: &ProjectivePoint| -> Vec<u8> {
                let a = AffinePoint::from(*p);
                let e = a.to_sec1_point(false);
                e.as_bytes().to_vec()
            };
            let scalar_from = |bytes: &[u8]| -> Scalar {
                let repr: <Scalar as PrimeField>::Repr = bytes.try_into().unwrap();
                Option::from(Scalar::from_repr(repr)).unwrap()
            };

            // (a, b) pairs: random ones, then edge cases.
            let n_minus_1 = -Scalar::ONE;
            let two = Scalar::ONE + Scalar::ONE;
            let pairs: Vec<(Scalar, Scalar)> = {
                let mut v = Vec::new();
                for i in 0..4u8 {
                    let mut a = pattern(0x40 + i, $n);
                    let mut b = pattern(0x50 + i, $n);
                    // Keep them below the order.
                    a[0] &= 0x3f;
                    b[0] &= 0x3f;
                    v.push((scalar_from(&a), scalar_from(&b)));
                }
                v.push((Scalar::ONE, Scalar::ONE));
                v.push((Scalar::ONE, n_minus_1));
                v.push((n_minus_1, n_minus_1));
                v.push((two, n_minus_1));
                v
            };
            let cases: Vec<String> = pairs
                .iter()
                .map(|(a, b)| {
                    let g = ProjectivePoint::GENERATOR;
                    let p = g * a;
                    let q = g * b;
                    let sum = p + q;
                    let a_q = q * a;
                    let lincomb = g * a + q * b;
                    let point_or_infinity = |p: &ProjectivePoint| -> Vec<u8> {
                        if bool::from(p.is_identity()) {
                            Vec::new()
                        } else {
                            point_bytes(p)
                        }
                    };
                    let (a_b, b_b) = (out.bytes(&scalar_bytes(a)), out.bytes(&scalar_bytes(b)));
                    let (p_b, q_b) = (out.bytes(&point_or_infinity(&p)), out.bytes(&point_or_infinity(&q)));
                    let sum_b = out.bytes(&point_or_infinity(&sum));
                    let aq_b = out.bytes(&point_or_infinity(&a_q));
                    let lin_b = out.bytes(&point_or_infinity(&lincomb));
                    let add = out.bytes(&scalar_bytes(&(a + b)));
                    let sub = out.bytes(&scalar_bytes(&(a - b)));
                    let mul = out.bytes(&scalar_bytes(&(a * b)));
                    let inv = out.bytes(&scalar_bytes(&Option::from(elliptic_curve::Field::invert(a)).unwrap()));
                    format!(
                        "EcArith {{ a: {a_b}, b: {b_b}, a_g: {p_b}, b_g: {q_b}, sum: {sum_b}, a_times_b_g: {aq_b}, lincomb: {lin_b}, \
                         a_plus_b: {add}, a_minus_b: {sub}, a_times_b: {mul}, a_inv: {inv} }}"
                    )
                })
                .collect();
            out.suite($name, "EcArith", cases);
        }};
    }
    curve!("p256_arith", p256, 32);
    curve!("p384_arith", p384, 48);
}

fn x25519_keygen(out: &mut Out) {
    let cases: Vec<String> = (0..6u8)
        .map(|i| {
            let private: [u8; 32] = pattern(0x60 + i, 32).try_into().unwrap();
            let public = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(private));
            format!(
                "KeyPair {{ private: {}, public: {} }}",
                out.bytes(&private),
                out.bytes(public.as_bytes())
            )
        })
        .collect();
    out.suite("x25519_keygen", "KeyPair", cases);
}

/// Ed25519 key derivation and deterministic signing over prefixes of the message.
fn ed25519_sign(out: &mut Out, msg: &[u8]) {
    use ed25519_dalek::Signer;
    let cases: Vec<String> = [0usize, 1, 3, 32, 63, 64, 65, 127, 128, 255, 1000, MSG_LEN]
        .iter()
        .enumerate()
        .map(|(i, &len)| {
            let private: [u8; 32] = pattern(0x80 + i as u8, 32).try_into().unwrap();
            let sk = ed25519_dalek::SigningKey::from_bytes(&private);
            let public = sk.verifying_key().to_bytes();
            let sig = sk.sign(&msg[..len]).to_bytes();
            format!(
                "Sign {{ private: {}, public: {}, msg_len: {len}, sig: {} }}",
                out.bytes(&private),
                out.bytes(&public),
                out.bytes(&sig)
            )
        })
        .collect();
    out.suite("ed25519_sign", "Sign", cases);
}

// =============================================================================

/// Poly1305 tags over the `poly1305` crate. Wycheproof has no Poly1305 file.
/// Starts from the RFC 8439 section 2.5.2 vector, then message lengths around
/// the 16-byte block and long ones.
fn poly1305(out: &mut Out, msg: &[u8]) {
    use poly1305::universal_hash::KeyInit;
    use poly1305::{Key, Poly1305};

    // The RFC 8439 section 2.5.2 vector, checked here so a regression in the
    // reference crate cannot slip into the vectors.
    let rfc_key = hex("85d6be7857556d337f4452fe42d506a80103808afb0db2fd4abff6af4149f51b");
    let rfc_msg = b"Cryptographic Forum Research Group";
    let rfc_tag = hex("a8061dc1305136c6c22b8baf0c0127a9");
    assert_eq!(
        Poly1305::new(&Key::try_from(&rfc_key[..]).unwrap())
            .compute_unpadded(rfc_msg)
            .as_slice(),
        &rfc_tag[..]
    );

    let mut cases: Vec<String> = vec![format!(
        "Mac {{ tc_id: 0, key: {}, msg: {}, tag: {}, result: Expected::Valid }}",
        out.bytes(&rfc_key),
        out.bytes(rfc_msg),
        out.bytes(&rfc_tag)
    )];

    let lens = [
        0usize, 1, 2, 15, 16, 17, 31, 32, 33, 63, 64, 65, 100, 255, 256, 257, 1000, 2048,
    ];
    cases.extend(lens.iter().enumerate().map(|(i, &len)| {
        let key: [u8; 32] = pattern(0x30 + i as u8, 32).try_into().unwrap();
        // Standard Poly1305 MAC semantics, as in the RFC self-check above.
        let tag = Poly1305::new(&Key::try_from(&key[..]).unwrap()).compute_unpadded(&msg[..len]);
        format!(
            "Mac {{ tc_id: {i}, key: {}, msg: {}, tag: {}, result: Expected::Valid }}",
            out.bytes(&key),
            out.bytes(&msg[..len]),
            out.bytes(&tag)
        )
    }));
    out.suite("poly1305", "Mac", cases);
}

/// ChaCha20 keystreams in the original DJB layout (64-bit nonce and block
/// counter) with the `chacha20` crate's legacy core, with counters chosen to
/// cross the 32-bit word boundary and to wrap. The core is driven directly,
/// as in the driver: the stream wrapper refuses to step the counter past its
/// wrap.
fn chacha20_djb(out: &mut Out, msg: &[u8]) {
    use chacha20::ChaChaCore;
    use chacha20::variants::Legacy;
    use cipher::{KeyIvInit, StreamCipherCore};

    fn keystream(key: &[u8; 32], nonce: &[u8; 8], counter: u64, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        for (b, chunk) in out.chunks_mut(64).enumerate() {
            let mut core = ChaChaCore::<chacha20::R20, Legacy>::new(key.into(), nonce.into());
            core.set_block_pos(counter.wrapping_add(b as u64));
            let mut ks = [0u8; 64];
            let zero = [0u8; 64];
            let buf = cipher::inout::InOutBuf::new(&zero, &mut ks).unwrap();
            let (blocks, _) = buf.into_chunks();
            core.apply_keystream_blocks_inout(blocks);
            for (x, k) in chunk.iter_mut().zip(&ks) {
                *x ^= k;
            }
        }
        out
    }

    let cases: Vec<String> = [
        (0u64, 1usize),
        (0, 32),
        (0, 63),
        (0, 64),
        (1, 65),
        (7, 200),
        (0, 1000),
        (0, MSG_LEN),
        (0xffff_fffd, 128),
        (0xffff_fffe, 200),
        (0xffff_ffff, 64),
        (0x1_0000_0000, 100),
        (0xffff_ffff_ffff_fffe, 128),
        (0xffff_ffff_ffff_ffff, 64),
    ]
    .iter()
    .enumerate()
    .map(|(i, &(counter, pt_len))| {
        let key: [u8; 32] = pattern(0x90 + i as u8, 32).try_into().unwrap();
        let nonce: [u8; 8] = pattern(0xa0 + i as u8, 8).try_into().unwrap();
        let ks = keystream(&key, &nonce, counter, pt_len);
        let mut ct = msg[..pt_len].to_vec();
        for (x, k) in ct.iter_mut().zip(&ks) {
            *x ^= k;
        }
        format!(
            "ChaChaDjb {{ key: {}, nonce: {}, counter: {counter:#x}, pt_len: {pt_len}, ct: {} }}",
            out.bytes(&key),
            out.bytes(&nonce),
            out.bytes(&ct)
        )
    })
    .collect();
    out.suite("chacha20_djb", "ChaChaDjb", cases);
}

/// OpenSSH `chacha20-poly1305@openssh.com` packets over the `chacha20`
/// (legacy) and `poly1305` crates: the length field under the header key
/// (second key half), the payload under the main key (first key half) at
/// block counter 1, and a Poly1305 tag, keyed by the first keystream block of
/// the main key, over the whole ciphertext. Every valid case is accompanied
/// by one with a tampered tag.
fn openssh_chacha20_poly1305(out: &mut Out, msg: &[u8]) {
    use chacha20::ChaChaCore;
    use chacha20::variants::Legacy;
    use cipher::{KeyIvInit, StreamCipherCore};
    use poly1305::universal_hash::KeyInit;
    use poly1305::{Key, Poly1305};

    fn keystream(key: &[u8; 32], nonce: &[u8; 8], counter: u64, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        for (b, chunk) in out.chunks_mut(64).enumerate() {
            let mut core = ChaChaCore::<chacha20::R20, Legacy>::new(key.into(), nonce.into());
            core.set_block_pos(counter.wrapping_add(b as u64));
            let mut ks = [0u8; 64];
            let zero = [0u8; 64];
            let buf = cipher::inout::InOutBuf::new(&zero, &mut ks).unwrap();
            let (blocks, _) = buf.into_chunks();
            core.apply_keystream_blocks_inout(blocks);
            for (x, k) in chunk.iter_mut().zip(&ks) {
                *x ^= k;
            }
        }
        out
    }

    let lens = [0usize, 1, 8, 12, 16, 28, 60, 64, 100, 256, 512, 1000];
    let seqs = [0u32, 1, 3, 0xffff_fffe];
    let mut cases: Vec<String> = Vec::new();
    for (i, &len) in lens.iter().enumerate() {
        let key: [u8; 64] = pattern(0x40 + i as u8, 64).try_into().unwrap();
        let nonce: [u8; 8] = pattern(0x50 + i as u8, 8).try_into().unwrap();
        let seq = seqs[i % seqs.len()];
        let main: [u8; 32] = key[..32].try_into().unwrap();
        let header: [u8; 32] = key[32..].try_into().unwrap();

        // The sequence number goes into the first half of the nonce.
        let mut n = nonce;
        for (b, s) in n.iter_mut().zip(seq.to_be_bytes()) {
            *b ^= s;
        }

        // Plaintext packet: length field, then the payload.
        let mut pt = (len as u32).to_be_bytes().to_vec();
        pt.extend_from_slice(&msg[..len]);

        // On-the-wire packet: length under the header key, payload under the
        // main key starting at block counter 1.
        let mut lenb = (len as u32).to_be_bytes();
        for (x, k) in lenb.iter_mut().zip(keystream(&header, &n, 0, 4)) {
            *x ^= k;
        }
        let mut ct = lenb.to_vec();
        let mut body = msg[..len].to_vec();
        for (x, k) in body.iter_mut().zip(keystream(&main, &n, 1, len)) {
            *x ^= k;
        }
        ct.extend_from_slice(&body);

        // The Poly1305 key is the first keystream block of the main key.
        let main_ks = keystream(&main, &n, 0, 32);
        let tag = Poly1305::new(&Key::try_from(&main_ks[..]).unwrap()).compute_unpadded(&ct);

        let tc_id = (2 * i) as u32;
        cases.push(format!(
            "OpenSsh {{ tc_id: {tc_id}, key: {}, nonce: {}, seq: {seq:#x}, msg: {}, ct: {}, tag: {}, result: Expected::Valid }}",
            out.bytes(&key),
            out.bytes(&nonce),
            out.bytes(&pt),
            out.bytes(&ct),
            out.bytes(&tag)
        ));

        // The twin case, with a tampered tag.
        let mut bad = tag;
        bad[0] ^= 1;
        let tc_id = tc_id + 1;
        cases.push(format!(
            "OpenSsh {{ tc_id: {tc_id}, key: {}, nonce: {}, seq: {seq:#x}, msg: {}, ct: {}, tag: {}, result: Expected::Invalid }}",
            out.bytes(&key),
            out.bytes(&nonce),
            out.bytes(&pt),
            out.bytes(&ct),
            out.bytes(&bad)
        ));
    }
    out.suite("openssh_chacha20_poly1305", "OpenSsh", cases);
}

fn main() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let w = Wycheproof::checkout(&out_dir);
    let mut out = Out::new(&out_dir);

    let msg = message();
    let msg_expr = out.bytes(&msg);
    let blob = out.flush_blob();
    writeln!(out.src, "/// The message the generated vectors are computed over.").unwrap();
    writeln!(
        out.src,
        "pub static MESSAGE: &[u8] = {{\n    static BLOB: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{blob}\"));\n    {msg_expr}\n}};"
    )
    .unwrap();

    let aad_expr = out.bytes(&long_aad());
    let blob = out.flush_blob();
    writeln!(
        out.src,
        "/// The additional data of the generated CCM cases with a long AAD."
    )
    .unwrap();
    writeln!(
        out.src,
        "pub static LONG_AAD: &[u8] = {{\n    static BLOB: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{blob}\"));\n    {aad_expr}\n}};"
    )
    .unwrap();

    digests(&mut out, &msg);
    shake(&mut out, &msg);
    for (file, suite) in [
        ("hmac_sha1", "hmac_sha1"),
        ("hmac_sha224", "hmac_sha224"),
        ("hmac_sha256", "hmac_sha256"),
        ("hmac_sha384", "hmac_sha384"),
        ("hmac_sha512", "hmac_sha512"),
        ("hmac_sha512_224", "hmac_sha512_224"),
        ("hmac_sha512_256", "hmac_sha512_256"),
        ("hmac_sha3_224", "hmac_sha3_224"),
        ("hmac_sha3_256", "hmac_sha3_256"),
        ("hmac_sha3_384", "hmac_sha3_384"),
        ("hmac_sha3_512", "hmac_sha3_512"),
    ] {
        mac(&mut out, &w, file, suite, |_| true);
    }
    for (file, suite) in [("hkdf_sha256", "hkdf_sha256"), ("hkdf_sha384", "hkdf_sha384")] {
        hkdf(&mut out, &w, file, suite);
    }

    aes_ecb_ctr(&mut out, &msg);
    cbc(&mut out, &w);
    aead(&mut out, &w, "aes_gcm", "aes_gcm", |_, _| Vec::new());
    // The AAD length encoding does not depend on the key size, and the AAD is
    // large: the 128-bit suite alone carries it.
    aead(&mut out, &w, "aes_ccm", "aes_ccm", |out, key_len| match key_len {
        16 => ccm_long_aad(out, key_len, &msg),
        _ => Vec::new(),
    });
    // CMAC groups with a 192-bit key are for AES-192, which does not exist
    // here; every other key size is kept so that rejection is tested.
    mac(&mut out, &w, "aes_cmac", "aes_cmac_128", |g| {
        key_size(g) != 192 && key_size(g) != 256
    });
    mac(&mut out, &w, "aes_cmac", "aes_cmac_256", |g| {
        key_size(g) != 192 && key_size(g) != 128
    });

    for rounds in [8, 12, 20] {
        chacha(&mut out, &msg, rounds);
    }
    for rounds in [8, 12] {
        chacha_poly1305(&mut out, &msg, rounds);
    }
    poly1305(&mut out, &msg);
    chacha20_djb(&mut out, &msg);
    openssh_chacha20_poly1305(&mut out, &msg);
    aead_suite(&mut out, &w, "chacha20_poly1305", "chacha20_poly1305", |_| true, &[]);

    rsa(&mut out, &w);

    ec_arith(&mut out);
    ec_kat(&mut out, &msg);
    dh(&mut out, &w, "ecdh_secp224r1_ecpoint", "p224_ecdh");
    dh(&mut out, &w, "ecdh_secp256r1_ecpoint", "p256_ecdh");
    dh(&mut out, &w, "ecdh_secp384r1_ecpoint", "p384_ecdh");
    dh(&mut out, &w, "ecdh_secp521r1_ecpoint", "p521_ecdh");
    ecdsa(&mut out, &w, "ecdsa_secp192r1_sha256_p1363", "p192_ecdsa");
    ecdsa(&mut out, &w, "ecdsa_secp224r1_sha256_p1363", "p224_ecdsa");
    ecdsa(&mut out, &w, "ecdsa_secp256r1_sha256_p1363", "p256_ecdsa");
    ecdsa(&mut out, &w, "ecdsa_secp384r1_sha384_p1363", "p384_ecdsa");
    ecdsa(&mut out, &w, "ecdsa_secp521r1_sha512_p1363", "p521_ecdsa");
    ecdsa(&mut out, &w, "ecdsa_secp256k1_sha256_p1363", "secp256k1_ecdsa");
    dh(&mut out, &w, "x25519", "x25519");
    x25519_keygen(&mut out);
    eddsa(&mut out, &w, "ed25519", "ed25519");
    ed25519_sign(&mut out, &msg);

    kem_keygen(&mut out, &w);
    kem_encaps(&mut out, &w);
    kem_decaps(&mut out, &w, "mlkem_768", "mlkem_768_decaps");
    kem_decaps(
        &mut out,
        &w,
        "mlkem_768_semi_expanded_decaps",
        "mlkem_768_decaps_expanded",
    );

    dsa_sign(&mut out, &w);
    dsa_verify(&mut out, &w);

    let mut src = String::new();
    writeln!(
        src,
        "const fn sub(blob: &'static [u8], off: usize, len: usize) -> &'static [u8] {{ blob.split_at(off).1.split_at(len).0 }}"
    )
    .unwrap();
    src.push_str(&out.src);
    fs::write(out_dir.join("vectors.rs"), src).unwrap();
    println!("cargo:rerun-if-changed=build.rs");
}

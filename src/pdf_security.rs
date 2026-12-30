//! Milestone E — PDF Security, Metadata Editing & Digital Signatures.
//!
//! Zero extra Cargo dependencies (reuses `lopdf`'s audited RustCrypto AES-256/SHA-2 stack):
//! - E1: Inline `/Info` Metadata Editor (`update_document_metadata_bytes`, UTF-16BE Unicode)
//! - E3: Pure-Rust PDF 2.0 Standard Security Handler V=5 / R=6 **AES-256-CBC** encryption
//!       (`encrypt_pdf_bytes_aes256`), natively supported by PDFium, Chrome, Edge, Acrobat & Preview
//! - E4: Signature inspection (`inspect_pdf_signatures`) and PKCS#12 signing prototype

use anyhow::{Context, Result};
use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
use lopdf::encryption::{EncryptionState, EncryptionVersion, Permissions};
use lopdf::{Dictionary, Object, StringFormat};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

// =============================================================================
// E1. Inline Document Metadata Editor
// =============================================================================

/// Updates `/Title`, `/Author`, `/Subject`, and `/Keywords` in the PDF `/Info` dictionary
/// (removing blank fields and clearing any stale XMP `/Metadata` stream so all viewers agree).
pub fn update_document_metadata_bytes(
    pdf_bytes: &[u8],
    title: &str,
    author: &str,
    subject: &str,
    keywords: &str,
) -> Result<Vec<u8>> {
    let mut ldoc = lopdf::Document::load_mem(pdf_bytes)
        .context("Failed to parse PDF for metadata update")?;
    if ldoc.is_encrypted() || ldoc.was_encrypted() {
        anyhow::bail!(
            "This PDF is password-protected. Remove the password first before editing properties."
        );
    }

    let info_id = match ldoc.trailer.get(b"Info").ok().and_then(|o| o.as_reference().ok()) {
        Some(id) => id,
        None => {
            let id = ldoc.add_object(Object::Dictionary(Dictionary::new()));
            ldoc.trailer.set("Info", Object::Reference(id));
            id
        }
    };

    if let Ok(Object::Dictionary(info)) = ldoc.get_object_mut(info_id) {
        for (key, val) in [
            ("Title", title.trim()),
            ("Author", author.trim()),
            ("Subject", subject.trim()),
            ("Keywords", keywords.trim()),
        ] {
            if val.is_empty() {
                info.remove(key.as_bytes());
            } else if val.is_ascii() {
                info.set(
                    key,
                    Object::String(val.as_bytes().to_vec(), StringFormat::Literal),
                );
            } else {
                let mut bytes = Vec::with_capacity(2 + val.len() * 2);
                bytes.extend_from_slice(&[0xFE, 0xFF]);
                for unit in val.encode_utf16() {
                    bytes.extend_from_slice(&unit.to_be_bytes());
                }
                info.set(key, Object::String(bytes, StringFormat::Hexadecimal));
            }
        }
    }

    // Clear stale XMP stream on Catalog so viewers don't show old XMP values over updated /Info
    if let Some(root_id) = ldoc.trailer.get(b"Root").ok().and_then(|o| o.as_reference().ok()) {
        if let Ok(Object::Dictionary(root)) = ldoc.get_object_mut(root_id) {
            root.remove(b"Metadata");
        }
    }

    let mut out = Vec::with_capacity(pdf_bytes.len() + 256);
    ldoc.save_to(&mut out)
        .context("Failed to serialize PDF with updated metadata")?;
    Ok(out)
}

// =============================================================================
// E3. Pure-Rust PDF AES-128-CBC Encryption (Standard Security Handler V=4, R=4)
// =============================================================================

/// User-facing encryption & permission settings for `File -> Protect / Encrypt PDF...`.
#[derive(Clone, Debug)]
pub struct PdfEncryptionOptions {
    pub user_password: String,
    pub owner_password: String,
    pub allow_print: bool,
    pub allow_copy: bool,
    pub allow_modify: bool,
}

impl Default for PdfEncryptionOptions {
    fn default() -> Self {
        Self {
            user_password: String::new(),
            owner_password: String::new(),
            allow_print: true,
            allow_copy: false,
            allow_modify: false,
        }
    }
}

/// Generates a strong random 32-char hex owner password using the OS CSPRNG so that
/// user-password opens strictly enforce Print / Copy / Modify restrictions.
/// Fails closed if the OS CSPRNG is unavailable (never falls back to predictable timestamps/PIDs).
pub fn generate_random_owner_password() -> Result<String> {
    let mut raw = [0u8; 16];
    crate::config_crypto::fill_os_random(&mut raw)
        .context("Failed to obtain OS random bytes for AES-256 owner password")?;
    let mut out = String::with_capacity(32);
    for b in raw {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(out)
}

/// Encrypts `pdf_bytes` with PDF 2.0 Standard Security Handler **V=5 / R=6 (AES-256-CBC / AESV3)**.
pub fn encrypt_pdf_bytes_aes256(
    pdf_bytes: &[u8],
    opts: &PdfEncryptionOptions,
) -> Result<Vec<u8>> {
    if opts.user_password.is_empty() && opts.owner_password.is_empty() {
        anyhow::bail!("Enter at least a User or Owner password to encrypt the PDF");
    }
    let mut ldoc = lopdf::Document::load_mem(pdf_bytes)
        .context("Failed to parse PDF for AES-256 encryption")?;
    if ldoc.is_encrypted() || ldoc.was_encrypted() {
        anyhow::bail!(
            "This PDF is password-protected. Remove the password first before re-encrypting."
        );
    }

    // Map user-facing permission toggles to ISO 32000-2 Table 22 permission flags
    let mut permissions = Permissions::COPYABLE_FOR_ACCESSIBILITY;
    if opts.allow_print {
        permissions |= Permissions::PRINTABLE | Permissions::PRINTABLE_IN_HIGH_QUALITY;
    }
    if opts.allow_modify {
        permissions |= Permissions::MODIFIABLE
            | Permissions::ANNOTABLE
            | Permissions::FILLABLE
            | Permissions::ASSEMBLABLE;
    }
    if opts.allow_copy {
        permissions |= Permissions::COPYABLE;
    }

    // Generate cryptographically random 256-bit File Encryption Key via OS CSPRNG
    let mut file_encryption_key = [0u8; 32];
    crate::config_crypto::fill_os_random(&mut file_encryption_key)
        .context("Failed to obtain OS random bytes for AES-256 file encryption key")?;

    // Ensure a unique 16-byte /ID exists in the trailer
    if ldoc.trailer.get(b"ID").is_err() {
        let mut file_id = [0u8; 16];
        crate::config_crypto::fill_os_random(&mut file_id)
            .context("Failed to obtain OS random bytes for PDF /ID")?;
        ldoc.trailer.set(
            "ID",
            Object::Array(vec![
                Object::String(file_id.to_vec(), StringFormat::Hexadecimal),
                Object::String(file_id.to_vec(), StringFormat::Hexadecimal),
            ]),
        );
    }

    let mut owner_pw = if opts.owner_password.is_empty() {
        generate_random_owner_password()?
    } else {
        opts.owner_password.clone()
    };

    let crypt_filters: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> = BTreeMap::from([(
        b"StdCF".to_vec(),
        Arc::new(Aes256CryptFilter) as Arc<dyn CryptFilter>,
    )]);

    let state = EncryptionState::try_from(EncryptionVersion::V5 {
        encrypt_metadata: true,
        crypt_filters,
        file_encryption_key: &file_encryption_key,
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: &owner_pw,
        user_password: &opts.user_password,
        permissions,
    })
    .map_err(|e| anyhow::anyhow!("Failed to initialize PDF 2.0 AES-256 encryption state: {e}"))?;

    // Zeroize sensitive key material immediately after EncryptionState initialization
    for b in &mut file_encryption_key {
        // SAFETY: `b` is a valid mutable reference to an initialized u8.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    // SAFETY: NUL bytes (0x00) are valid UTF-8.
    for b in unsafe { owner_pw.as_bytes_mut() } {
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    owner_pw.clear();

    ldoc.encrypt(&state)
        .map_err(|e| anyhow::anyhow!("Failed to encrypt PDF objects with AES-256: {e}"))?;

    if ldoc.version.as_str() < "2.0" {
        ldoc.version = "2.0".to_string();
    }

    let mut out = Vec::with_capacity(pdf_bytes.len() + 2048);
    ldoc.save_to(&mut out)
        .context("Failed to serialize AES-256 encrypted PDF")?;
    Ok(out)
}

// =============================================================================
// E3b. True Append-Only PDF Incremental Save (ISO 32000-1 §7.5.6)
// =============================================================================

/// Parses the last `startxref <offset>` byte offset from the tail of a PDF buffer.
fn parse_last_startxref(pdf_bytes: &[u8]) -> Option<u64> {
    let tail_start = pdf_bytes.len().saturating_sub(4096);
    let tail = &pdf_bytes[tail_start..];
    let needle = b"startxref";
    let rel = tail.windows(needle.len()).rposition(|w| w == needle)?;
    let after = &tail[rel + needle.len()..];
    let mut i = 0usize;
    while i < after.len() && after[i].is_ascii_whitespace() {
        i += 1;
    }
    let start = i;
    while i < after.len() && after[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return None;
    }
    let offset = std::str::from_utf8(&after[start..i]).ok()?.parse::<u64>().ok()?;
    if offset < pdf_bytes.len() as u64 {
        Some(offset)
    } else {
        None
    }
}

/// Appends an ISO 32000-1 §7.5.8 Cross-Reference Stream (`/Type /XRef`) incremental update
/// onto a PDF 1.5+ document without altering `orig_bytes` byte-for-byte.
fn build_incremental_xref_stream_update(
    orig_bytes: &[u8],
    orig_doc: &lopdf::Document,
    edited_doc: &lopdf::Document,
) -> Result<Vec<u8>> {
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use lopdf::Object;
    use std::io::Write;

    let prev_startxref = parse_last_startxref(orig_bytes)
        .context("Could not locate valid startxref offset in original PDF")?;

    let mut changed: Vec<(lopdf::ObjectId, &Object)> = Vec::new();
    for (&obj_id, edited_obj) in &edited_doc.objects {
        if orig_doc.objects.get(&obj_id) != Some(edited_obj) {
            changed.push((obj_id, edited_obj));
        }
    }
    changed.sort_by_key(|(id, _)| (id.0, id.1));

    let new_root = edited_doc
        .trailer
        .get(b"Root")
        .or_else(|_| orig_doc.trailer.get(b"Root"))
        .cloned()
        .context("Edited PDF trailer is missing /Root")?;
    let new_info = edited_doc.trailer.get(b"Info").ok().cloned();
    let new_id = edited_doc
        .trailer
        .get(b"ID")
        .or_else(|_| orig_doc.trailer.get(b"ID"))
        .ok()
        .cloned();

    let root_changed = orig_doc.trailer.get(b"Root").ok() != Some(&new_root);
    let info_changed = orig_doc.trailer.get(b"Info").ok() != new_info.as_ref();
    if changed.is_empty() && !root_changed && !info_changed {
        return Ok(orig_bytes.to_vec());
    }

    let mut out = Vec::with_capacity(orig_bytes.len() + 8192);
    out.extend_from_slice(orig_bytes);
    if !out.ends_with(b"\n") && !out.ends_with(b"\r") {
        out.push(b'\n');
    }

    let mut xref_entries: Vec<(u32, u64, u16)> = Vec::with_capacity(changed.len() + 1);
    for ((obj_num, gen_num), obj) in changed {
        let offset = out.len() as u64;
        writeln!(out, "{obj_num} {gen_num} obj")?;
        if let Object::Stream(stream) = obj {
            let mut s_clone = stream.clone();
            s_clone
                .dict
                .set("Length", Object::Integer(s_clone.content.len() as i64));
            lopdf::Writer::write_object(&mut out, &Object::Stream(s_clone))?;
        } else {
            lopdf::Writer::write_object(&mut out, obj)?;
        }
        out.extend_from_slice(b"\nendobj\n");
        xref_entries.push((obj_num, offset, gen_num));
    }

    // Allocate a fresh indirect object number for the appended Cross-Reference Stream itself.
    let max_existing = orig_doc
        .max_id
        .max(edited_doc.max_id)
        .max(orig_doc.reference_table.size.saturating_sub(1))
        .max(xref_entries.last().map(|e| e.0).unwrap_or(0));
    let xref_obj_num = max_existing
        .checked_add(1)
        .context("PDF object ID overflow while building XRef stream")?;
    let xref_offset = out.len() as u64;
    xref_entries.push((xref_obj_num, xref_offset, 0));

    // Coalesce contiguous object numbers into `/Index [first count ...]`.
    let mut index_arr: Vec<Object> = Vec::new();
    let mut idx = 0usize;
    while idx < xref_entries.len() {
        let run_start = xref_entries[idx].0;
        let mut run_len = 1u32;
        while idx + (run_len as usize) < xref_entries.len()
            && xref_entries[idx + (run_len as usize)].0 == run_start + run_len
        {
            run_len += 1;
        }
        index_arr.push(Object::Integer(run_start as i64));
        index_arr.push(Object::Integer(run_len as i64));
        idx += run_len as usize;
    }

    // Encode binary XRef stream entries with `/W [1 8 2]` (type=1, 8-byte BE offset, 2-byte BE gen).
    let mut raw_xref = Vec::with_capacity(xref_entries.len() * 11);
    for &(_obj_num, offset, gen_num) in &xref_entries {
        raw_xref.push(1u8);
        raw_xref.extend_from_slice(&offset.to_be_bytes());
        raw_xref.extend_from_slice(&gen_num.to_be_bytes());
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&raw_xref)?;
    let compressed = encoder.finish()?;

    let new_size = xref_obj_num + 1;
    let mut xref_dict = lopdf::Dictionary::new();
    xref_dict.set("Type", Object::Name(b"XRef".to_vec()));
    xref_dict.set("Size", Object::Integer(new_size as i64));
    xref_dict.set("Prev", Object::Integer(prev_startxref as i64));
    xref_dict.set("Index", Object::Array(index_arr));
    xref_dict.set(
        "W",
        Object::Array(vec![
            Object::Integer(1),
            Object::Integer(8),
            Object::Integer(2),
        ]),
    );
    xref_dict.set("Root", new_root);
    if let Some(info) = new_info {
        xref_dict.set("Info", info);
    }
    if let Some(id) = new_id {
        xref_dict.set("ID", id);
    }
    xref_dict.set("Filter", Object::Name(b"FlateDecode".to_vec()));
    xref_dict.set("Length", Object::Integer(compressed.len() as i64));

    writeln!(out, "{xref_obj_num} 0 obj")?;
    lopdf::Writer::write_object(&mut out, &Object::Dictionary(xref_dict))?;
    out.extend_from_slice(b"\nstream\n");
    out.extend_from_slice(&compressed);
    out.extend_from_slice(b"\nendstream\nendobj\n");
    writeln!(out, "startxref\n{xref_offset}\n%%EOF")?;

    Ok(out)
}

/// Builds a true append-only PDF incremental update from `orig_bytes` (the exact bytes
/// currently on disk) and `edited_bytes` (the edited document bytes).
///
/// Guarantees:
/// - `out[..orig_bytes.len()] == orig_bytes` verbatim (preserving prior digital signatures'
///   `ByteRange` byte offsets and cryptographic digests).
/// - Appends only new or modified indirect objects plus a matching xref section:
///   - Classic ASCII `xref` table + `trailer` for PDF 1.0–1.4 cross-reference table files.
///   - ISO 32000-1 §7.5.8 Cross-Reference Stream (`/Type /XRef`) for PDF 1.5+ files.
/// - Returns `Err` only if `orig_bytes` is encrypted (callers fall back cleanly to full save).
pub fn build_incremental_pdf_update(
    orig_bytes: &[u8],
    edited_bytes: &[u8],
) -> Result<Vec<u8>> {
    let orig_doc = lopdf::Document::load_mem(orig_bytes)
        .context("Failed to parse original PDF for incremental save")?;
    if orig_doc.is_encrypted() {
        anyhow::bail!("Incremental save is not supported on encrypted PDFs; using full save");
    }
    let edited_doc = lopdf::Document::load_mem(edited_bytes)
        .context("Failed to parse edited PDF for incremental save")?;

    if matches!(
        orig_doc.reference_table.cross_reference_type,
        lopdf::xref::XrefType::CrossReferenceStream
    ) {
        return build_incremental_xref_stream_update(orig_bytes, &orig_doc, &edited_doc);
    }

    let mut inc = lopdf::IncrementalDocument::create_from(orig_bytes.to_vec(), orig_doc);

    let mut changed_count = 0usize;
    for (&obj_id, edited_obj) in &edited_doc.objects {
        if inc.get_prev_documents().objects.get(&obj_id) != Some(edited_obj) {
            inc.new_document.objects.insert(obj_id, edited_obj.clone());
            changed_count += 1;
        }
    }

    // Sync trailer /Root and /Info so readers resolve the updated object graph
    let mut trailer_changed = false;
    if let Ok(new_root) = edited_doc.trailer.get(b"Root").cloned() {
        if inc.get_prev_documents().trailer.get(b"Root").ok() != Some(&new_root) {
            trailer_changed = true;
        }
        inc.new_document.trailer.set("Root", new_root);
    }
    if let Ok(new_info) = edited_doc.trailer.get(b"Info").cloned() {
        if inc.get_prev_documents().trailer.get(b"Info").ok() != Some(&new_info) {
            trailer_changed = true;
        }
        inc.new_document.trailer.set("Info", new_info);
    } else if inc.get_prev_documents().trailer.has(b"Info") {
        inc.new_document.trailer.remove(b"Info");
        trailer_changed = true;
    }

    if changed_count == 0 && !trailer_changed {
        return Ok(orig_bytes.to_vec());
    }

    inc.new_document.max_id = inc.new_document.max_id.max(edited_doc.max_id);

    let mut out = Vec::with_capacity(orig_bytes.len() + 4096);
    inc.save_to(&mut out)
        .context("Failed to serialize incremental PDF update")?;
    Ok(out)
}

// =============================================================================
// E4. Pure-Rust Cryptographic Digital Signatures (PKCS#12 Sign & CMS Verify)
// =============================================================================

/// Cryptographic verification outcome for an embedded PDF CMS/PKCS#7 signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignatureCryptoStatus {
    /// ByteRange digest matches and RSA PKCS#1 v1.5 signature verified against embedded self-signed cert.
    ValidSelfSigned,
    /// ByteRange digest matches and RSA PKCS#1 v1.5 signature verified against embedded cert
    /// (OS root CA trust store is not queried).
    ValidCert { issuer: String },
    /// ByteRange digest and cryptographic signature verified, but the signing certificate has since expired.
    CertificateExpired,
    /// ByteRange digest mismatch or cryptographic signature verification failed.
    Invalid(String),
    /// Signature uses an unsupported algorithm or could not be parsed.
    Unverified(String),
}

impl SignatureCryptoStatus {
    /// Returns a concise, honest status label for UI display.
    /// Does not claim CA trust until verified against an OS certificate trust store.
    pub fn status_label(&self, covers_whole_file: bool) -> String {
        match self {
            Self::ValidSelfSigned => {
                if covers_whole_file {
                    "Intact (self-signed; identity not verified)".to_string()
                } else {
                    "Intact (self-signed; updated after sign)".to_string()
                }
            }
            Self::ValidCert { .. } => {
                if covers_whole_file {
                    "Intact (signer identity not verified)".to_string()
                } else {
                    "Intact (signer identity not verified; updated after sign)".to_string()
                }
            }
            Self::CertificateExpired => {
                if covers_whole_file {
                    "Certificate expired (signature intact)".to_string()
                } else {
                    "Certificate expired (updated after sign)".to_string()
                }
            }
            Self::Invalid(msg) => format!("INVALID ({msg})"),
            Self::Unverified(msg) => {
                if covers_whole_file {
                    format!("Unverified ({msg})")
                } else {
                    format!("Modified After Sign ({msg})")
                }
            }
        }
    }

    pub fn is_crypto_valid(&self) -> bool {
        matches!(self, Self::ValidSelfSigned | Self::ValidCert { .. })
    }
}

/// Inspected & cryptographically verified digital signature metadata found in a PDF.
#[derive(Clone, Debug)]
pub struct PdfSignatureInfo {
    pub signer_name: String,
    pub reason: String,
    pub date: String,
    pub sub_filter: String,
    pub covers_whole_file: bool,
    pub byte_range_ok: bool,
    pub crypto_status: SignatureCryptoStatus,
}

const OID_ID_DATA: der::oid::ObjectIdentifier =
    der::oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.1");
const OID_SIGNED_DATA: der::oid::ObjectIdentifier =
    der::oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.2");
const OID_CONTENT_TYPE: der::oid::ObjectIdentifier =
    der::oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.3");
const OID_MESSAGE_DIGEST: der::oid::ObjectIdentifier =
    der::oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.4");
const OID_SHA1: der::oid::ObjectIdentifier =
    der::oid::ObjectIdentifier::new_unwrap("1.3.14.3.2.26");
const OID_SHA256: der::oid::ObjectIdentifier =
    der::oid::ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.1");
const OID_SHA384: der::oid::ObjectIdentifier =
    der::oid::ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.2");
const OID_SHA512: der::oid::ObjectIdentifier =
    der::oid::ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.3");
const OID_RSA_ENCRYPTION: der::oid::ObjectIdentifier =
    der::oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1");
const OID_SHA256_WITH_RSA: der::oid::ObjectIdentifier =
    der::oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.11");

/// Verifies a detached DER CMS/PKCS#7 signature against the two `ByteRange` byte slices.
fn verify_cms_detached_signature(
    contents_raw: &[u8],
    part1: &[u8],
    part2: &[u8],
) -> (SignatureCryptoStatus, Option<String>) {
    use cms::cert::CertificateChoices;
    use cms::content_info::ContentInfo;
    use cms::signed_data::{SignedData, SignerIdentifier};
    use der::{Decode, Encode, SliceReader};
    use rsa::pkcs1v15::{Signature as RsaSig, VerifyingKey};
    use rsa::pkcs8::DecodePublicKey;
    use rsa::signature::Verifier;
    use sha2::Digest;

    // PDF `/Contents` is zero-padded to the reserved slot length; read only the leading DER TLV.
    let content_info = match SliceReader::new(contents_raw).and_then(|mut r| ContentInfo::decode(&mut r)) {
        Ok(ci) => ci,
        Err(e) => {
            return (
                SignatureCryptoStatus::Invalid(format!("malformed CMS: {e}")),
                None,
            );
        }
    };
    if content_info.content_type != OID_SIGNED_DATA {
        return (
            SignatureCryptoStatus::Unverified("not CMS SignedData".to_string()),
            None,
        );
    }
    let signed_data = match content_info.content.decode_as::<SignedData>() {
        Ok(sd) => sd,
        Err(e) => {
            return (
                SignatureCryptoStatus::Invalid(format!("malformed SignedData: {e}")),
                None,
            );
        }
    };
    let Some(signer_info) = signed_data.signer_infos.0.iter().next() else {
        return (
            SignatureCryptoStatus::Invalid("missing SignerInfo".to_string()),
            None,
        );
    };

    // Locate the signer's X.509 certificate in SignedData.certificates
    let certs: Vec<&x509_cert::Certificate> = signed_data
        .certificates
        .as_ref()
        .map(|set| {
            set.0
                .iter()
                .filter_map(|c| match c {
                    CertificateChoices::Certificate(cert) => Some(cert),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();

    const OID_SUBJECT_KEY_ID: der::oid::ObjectIdentifier =
        der::oid::ObjectIdentifier::new_unwrap("2.5.29.14");
    const OID_CONTENT_TYPE: der::oid::ObjectIdentifier =
        der::oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.3");

    let matched_cert = match &signer_info.sid {
        SignerIdentifier::IssuerAndSerialNumber(ias) => certs.iter().copied().find(|c| {
            c.tbs_certificate().issuer() == &ias.issuer
                && c.tbs_certificate().serial_number() == &ias.serial_number
        }),
        SignerIdentifier::SubjectKeyIdentifier(ski) => certs.iter().copied().find(|c| {
            c.tbs_certificate()
                .extensions()
                .is_some_and(|exts| {
                    exts.iter().any(|ext| {
                        ext.extn_id == OID_SUBJECT_KEY_ID
                            && der::asn1::OctetString::from_der(ext.extn_value.as_bytes())
                                .ok()
                                .is_some_and(|os| os.as_bytes() == ski.0.as_bytes())
                    })
                })
        }),
    };
    let Some(cert) = matched_cert else {
        return (
            SignatureCryptoStatus::Invalid(
                "no matching embedded X.509 certificate for SignerIdentifier".to_string(),
            ),
            None,
        );
    };

    let cert_subject = cert.tbs_certificate().subject().to_string();
    let cert_issuer = cert.tbs_certificate().issuer().to_string();
    let is_self_signed = cert.tbs_certificate().subject() == cert.tbs_certificate().issuer();

    // Check certificate validity window (notBefore ..= notAfter) against current system time.
    // Record expiry rather than returning Invalid early so cryptographically intact signatures
    // made with a now-expired cert report "Certificate expired" (while tampered ones still report INVALID).
    let now = std::time::SystemTime::now();
    let validity = cert.tbs_certificate().validity();
    if now < validity.not_before.to_system_time() {
        return (
            SignatureCryptoStatus::Invalid("signing certificate is not yet valid".to_string()),
            Some(cert_subject),
        );
    }
    let cert_expired = now > validity.not_after.to_system_time();

    let Ok(spki_der) = cert.tbs_certificate().subject_public_key_info().to_der() else {
        return (
            SignatureCryptoStatus::Unverified("could not encode SPKI".to_string()),
            Some(cert_subject),
        );
    };
    let Ok(pub_key) = rsa::PublicKey::from_public_key_der(&spki_der) else {
        return (
            SignatureCryptoStatus::Unverified("non-RSA public key".to_string()),
            Some(cert_subject),
        );
    };

    let Ok(rsa_sig) = RsaSig::try_from(signer_info.signature.as_bytes()) else {
        return (
            SignatureCryptoStatus::Invalid("invalid RSA signature bytes".to_string()),
            Some(cert_subject),
        );
    };

    let digest_oid = signer_info.digest_alg.oid;
    if digest_oid == OID_SHA1 {
        return (
            SignatureCryptoStatus::Invalid(
                "weak SHA-1 digest is deprecated and not trusted".to_string(),
            ),
            Some(cert_subject),
        );
    }

    const OID_RSA_ENCRYPTION: der::oid::ObjectIdentifier =
        der::oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1");
    const OID_SHA256_RSA: der::oid::ObjectIdentifier =
        der::oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.11");
    const OID_SHA384_RSA: der::oid::ObjectIdentifier =
        der::oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.12");
    const OID_SHA512_RSA: der::oid::ObjectIdentifier =
        der::oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.13");
    let sig_alg_oid = signer_info.signature_algorithm.oid;
    let sig_alg_matches = sig_alg_oid == OID_RSA_ENCRYPTION
        || (digest_oid == OID_SHA256 && sig_alg_oid == OID_SHA256_RSA)
        || (digest_oid == OID_SHA384 && sig_alg_oid == OID_SHA384_RSA)
        || (digest_oid == OID_SHA512 && sig_alg_oid == OID_SHA512_RSA);
    if !sig_alg_matches {
        return (
            SignatureCryptoStatus::Unverified(format!(
                "unsupported or mismatched signature algorithm OID {sig_alg_oid}"
            )),
            Some(cert_subject),
        );
    }

    // Helper: compute digest of ByteRange slices for the chosen hash OID
    let computed_digest: Vec<u8> = if digest_oid == OID_SHA256 {
        let mut h = sha2::Sha256::new();
        h.update(part1);
        h.update(part2);
        h.finalize().to_vec()
    } else if digest_oid == OID_SHA384 {
        let mut h = sha2::Sha384::new();
        h.update(part1);
        h.update(part2);
        h.finalize().to_vec()
    } else if digest_oid == OID_SHA512 {
        let mut h = sha2::Sha512::new();
        h.update(part1);
        h.update(part2);
        h.finalize().to_vec()
    } else {
        return (
            SignatureCryptoStatus::Unverified(format!("unsupported digest OID {digest_oid}")),
            Some(cert_subject),
        );
    };

    // Determine message bytes over which the RSA signature is verified:
    // - If signedAttrs are present (RFC 5652 §5.4 / §11.2): require exactly one single-valued
    //   messageDigest matching computed_digest, verify contentType if present, then verify RSA
    //   signature over DER-encoded SET OF Attribute (`signed_attrs.to_der()`).
    // - Otherwise (noattr): verify RSA signature directly over `part1 || part2`.
    let signed_payload: Vec<u8> = if let Some(ref attrs) = signer_info.signed_attrs {
        let mut found_md: Option<Vec<u8>> = None;
        let mut md_count = 0usize;
        let mut ct_count = 0usize;
        for attr in attrs.iter() {
            if attr.oid == OID_MESSAGE_DIGEST {
                md_count += 1;
                if md_count > 1 || attr.values.len() != 1 {
                    return (
                        SignatureCryptoStatus::Invalid(
                            "RFC 5652 violation: duplicate or multi-value messageDigest".to_string(),
                        ),
                        Some(cert_subject),
                    );
                }
                if let Some(val) = attr.values.iter().next() {
                    if let Ok(os) = val.decode_as::<der::asn1::OctetString>() {
                        found_md = Some(os.as_bytes().to_vec());
                    }
                }
            } else if attr.oid == OID_CONTENT_TYPE {
                ct_count += 1;
                if ct_count > 1 || attr.values.len() != 1 {
                    return (
                        SignatureCryptoStatus::Invalid(
                            "RFC 5652 violation: duplicate or multi-value contentType".to_string(),
                        ),
                        Some(cert_subject),
                    );
                }
                if let Some(val) = attr.values.iter().next() {
                    match val.decode_as::<der::oid::ObjectIdentifier>() {
                        Ok(ct_oid) if ct_oid == signed_data.encap_content_info.econtent_type => {}
                        _ => {
                            return (
                                SignatureCryptoStatus::Invalid(
                                    "signedAttrs contentType does not match encapsulated content"
                                        .to_string(),
                                ),
                                Some(cert_subject),
                            );
                        }
                    }
                }
            }
        }
        if ct_count == 0 {
            return (
                SignatureCryptoStatus::Invalid(
                    "RFC 5652 violation: signedAttrs missing contentType".to_string(),
                ),
                Some(cert_subject),
            );
        }
        match found_md {
            Some(md) if md == computed_digest => {}
            Some(_) => {
                return (
                    SignatureCryptoStatus::Invalid("digest mismatch / document tampered".to_string()),
                    Some(cert_subject),
                );
            }
            None => {
                return (
                    SignatureCryptoStatus::Invalid("signedAttrs missing messageDigest".to_string()),
                    Some(cert_subject),
                );
            }
        }
        match attrs.to_der() {
            Ok(bytes) => bytes,
            Err(e) => {
                return (
                    SignatureCryptoStatus::Invalid(format!("failed to encode signedAttrs: {e}")),
                    Some(cert_subject),
                );
            }
        }
    } else {
        let mut buf = Vec::with_capacity(part1.len() + part2.len());
        buf.extend_from_slice(part1);
        buf.extend_from_slice(part2);
        buf
    };

    let verified = if digest_oid == OID_SHA256 {
        VerifyingKey::<sha2::Sha256>::new(pub_key).verify(&signed_payload, &rsa_sig).is_ok()
    } else if digest_oid == OID_SHA384 {
        VerifyingKey::<sha2::Sha384>::new(pub_key).verify(&signed_payload, &rsa_sig).is_ok()
    } else {
        VerifyingKey::<sha2::Sha512>::new(pub_key).verify(&signed_payload, &rsa_sig).is_ok()
    };

    if !verified {
        return (
            SignatureCryptoStatus::Invalid("cryptographic signature mismatch".to_string()),
            Some(cert_subject),
        );
    }

    let status = if cert_expired {
        SignatureCryptoStatus::CertificateExpired
    } else if is_self_signed {
        SignatureCryptoStatus::ValidSelfSigned
    } else {
        SignatureCryptoStatus::ValidCert {
            issuer: cert_issuer,
        }
    };
    (status, Some(cert_subject))
}

/// Scans `pdf_bytes` for PDF digital signature dictionaries (`/Type /Sig`), checks
/// `/ByteRange` coverage, and cryptographically verifies the embedded CMS/PKCS#7
/// detached signature against the exact `ByteRange` slices.
pub fn inspect_pdf_signatures(pdf_bytes: &[u8]) -> Vec<PdfSignatureInfo> {
    let Ok(ldoc) = lopdf::Document::load_mem(pdf_bytes) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for obj in ldoc.objects.values() {
        let Ok(dict) = obj.as_dict() else {
            continue;
        };
        let is_sig = dict
            .get(b"Type")
            .ok()
            .and_then(|o| o.as_name().ok())
            .is_some_and(|n| n == b"Sig");
        if !is_sig {
            continue;
        }
        let mut signer_name = dict
            .get(b"Name")
            .ok()
            .and_then(|o| o.as_str().ok())
            .map(|b| String::from_utf8_lossy(b).trim().to_string())
            .unwrap_or_default();
        let reason = dict
            .get(b"Reason")
            .ok()
            .and_then(|o| o.as_str().ok())
            .map(|b| String::from_utf8_lossy(b).trim().to_string())
            .unwrap_or_default();
        let date = dict
            .get(b"M")
            .ok()
            .and_then(|o| o.as_str().ok())
            .map(|b| String::from_utf8_lossy(b).trim().to_string())
            .unwrap_or_default();
        let sub_filter = dict
            .get(b"SubFilter")
            .ok()
            .and_then(|o| o.as_name().ok())
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_else(|| "adbe.pkcs7.detached".to_string());

        let contents_bytes = dict
            .get(b"Contents")
            .ok()
            .and_then(|o| o.as_str().ok());
        let contents_non_empty = contents_bytes.is_some_and(|b| b.iter().any(|&x| x != 0));

        let byte_range_vals: Option<(usize, usize, usize, usize)> = dict
            .get(b"ByteRange")
            .ok()
            .and_then(|o| o.as_array().ok())
            .and_then(|arr| {
                if arr.len() != 4 {
                    return None;
                }
                let vals: Vec<usize> = arr
                    .iter()
                    .filter_map(|v| v.as_i64().ok())
                    .filter(|&v| v >= 0)
                    .map(|v| v as usize)
                    .collect();
                if vals.len() == 4 {
                    Some((vals[0], vals[1], vals[2], vals[3]))
                } else {
                    None
                }
            });

        let (byte_range_ok, covers_whole_file, crypto_status) = match (byte_range_vals, contents_bytes) {
            (Some((o1, l1, o2, l2)), Some(cb)) if contents_non_empty => {
                let in_bounds = o1 == 0
                    && l1 > 0
                    && o2 > l1
                    && o2.saturating_add(l2) <= pdf_bytes.len();
                let full = in_bounds
                    && pdf_bytes[o2 + l2..].iter().all(|b| b.is_ascii_whitespace());
                if !in_bounds {
                    (false, false, SignatureCryptoStatus::Invalid("ByteRange out of bounds".to_string()))
                } else if !byte_range_gap_matches_contents(&pdf_bytes[l1..o2], cb) {
                    (
                        false,
                        false,
                        SignatureCryptoStatus::Invalid(
                            "ByteRange gap contains unexpected/injected content".to_string(),
                        ),
                    )
                } else {
                    let (st, cert_subj) = verify_cms_detached_signature(
                        cb,
                        &pdf_bytes[o1..o1 + l1],
                        &pdf_bytes[o2..o2 + l2],
                    );
                    if signer_name.is_empty() {
                        if let Some(subj) = cert_subj {
                            signer_name = subj;
                        }
                    }
                    (true, full, st)
                }
            }
            _ => (false, false, SignatureCryptoStatus::Invalid("missing ByteRange or Contents".to_string())),
        };

        if signer_name.is_empty() {
            signer_name = "Unknown Signer".to_string();
        }

        out.push(PdfSignatureInfo {
            signer_name,
            reason,
            date,
            sub_filter,
            covers_whole_file,
            byte_range_ok,
            crypto_status,
        });
    }
    out
}

/// Validates that the excluded ByteRange gap `pdf_bytes[l1..o2]` contains ONLY the
/// hex-encoded `/Contents` token `<[0-9A-Fa-f]*>` matching `contents_raw` (blocking
/// PDF ByteRange gap-injection / shadow attacks).
fn byte_range_gap_matches_contents(gap: &[u8], contents_raw: &[u8]) -> bool {
    let trimmed = {
        let mut s = gap;
        while let Some((&first, rest)) = s.split_first() {
            if first.is_ascii_whitespace() {
                s = rest;
            } else {
                break;
            }
        }
        while let Some((&last, rest)) = s.split_last() {
            if last.is_ascii_whitespace() {
                s = rest;
            } else {
                break;
            }
        }
        s
    };
    if trimmed.len() < 4 || trimmed[0] != b'<' || trimmed[trimmed.len() - 1] != b'>' {
        return false;
    }
    let inner = &trimmed[1..trimmed.len() - 1];
    let mut decoded = Vec::with_capacity(inner.len() / 2);
    let mut hi: Option<u8> = None;
    for &b in inner {
        if b.is_ascii_whitespace() {
            continue;
        }
        let nibble = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            b'A'..=b'F' => b - b'A' + 10,
            _ => return false,
        };
        if let Some(h) = hi.take() {
            decoded.push((h << 4) | nibble);
        } else {
            hi = Some(nibble);
        }
    }
    if let Some(h) = hi {
        decoded.push(h << 4);
    }
    // Strip trailing NUL padding on both sides and compare exact CMS bytes
    let d_trim = decoded.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
    let c_trim = contents_raw.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
    d_trim > 0 && d_trim == c_trim && decoded[..d_trim] == contents_raw[..c_trim]
}

/// Formats the current UTC time as a PDF date string (`D:YYYYMMDDHHmmSSZ`).
fn format_pdf_utc_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;
    // Howard Hinnant civil-from-days algorithm (Gregorian UTC)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("D:{year:04}{m:02}{d:02}{hh:02}{mm:02}{ss:02}Z")
}

/// Builds a standards-compliant DER-encoded RFC 5652 CMS `SignedData` detached signature
/// (`adbe.pkcs7.detached`, RSA PKCS#1 v1.5 + SHA-256) in 100% pure Rust.
fn build_detached_cms_sha256_rsa(
    to_sign: &[u8],
    rsa_key: &rsa::PrivateKey,
    cert_chain: &[x509_cert::Certificate],
) -> Result<Vec<u8>> {
    use cms::cert::{CertificateChoices, IssuerAndSerialNumber};
    use cms::content_info::{CmsVersion, ContentInfo};
    use cms::signed_data::{
        CertificateSet, EncapsulatedContentInfo, SignedData, SignerIdentifier, SignerInfo,
        SignerInfos,
    };
    use der::asn1::{OctetString, SetOfVec};
    use der::{Any, Encode};
    use rsa::pkcs1v15::SigningKey;
    use rsa::signature::{SignatureEncoding, Signer};
    use sha2::Digest;
    use x509_cert::attr::{Attribute, AttributeValue};
    use x509_cert::spki::AlgorithmIdentifierOwned;

    let leaf = cert_chain
        .first()
        .context("PKCS#12 keystore contains no X.509 certificate")?;

    let sha256_alg = AlgorithmIdentifierOwned {
        oid: OID_SHA256,
        parameters: Some(Any::null()),
    };
    let rsa_alg = AlgorithmIdentifierOwned {
        oid: OID_RSA_ENCRYPTION,
        parameters: Some(Any::null()),
    };
    let _ = OID_SHA256_WITH_RSA;

    // 1. Compute SHA-256 digest of the PDF ByteRange bytes
    let digest_bytes = sha2::Sha256::digest(to_sign).to_vec();

    // 2. Build RFC 5652 signedAttrs: contentType (id-data) + messageDigest
    let mut ct_vals = SetOfVec::<AttributeValue>::new();
    ct_vals
        .insert(Any::encode_from(&OID_ID_DATA).context("encode contentType OID")?)
        .map_err(|e| anyhow::anyhow!("insert contentType: {e}"))?;
    let ct_attr = Attribute {
        oid: OID_CONTENT_TYPE,
        values: ct_vals,
    };

    let mut md_vals = SetOfVec::<AttributeValue>::new();
    let md_os = OctetString::new(digest_bytes).map_err(|e| anyhow::anyhow!("OctetString: {e}"))?;
    md_vals
        .insert(Any::encode_from(&md_os).context("encode messageDigest")?)
        .map_err(|e| anyhow::anyhow!("insert messageDigest: {e}"))?;
    let md_attr = Attribute {
        oid: OID_MESSAGE_DIGEST,
        values: md_vals,
    };

    let mut signed_attrs = SetOfVec::<Attribute>::new();
    signed_attrs
        .insert(ct_attr)
        .map_err(|e| anyhow::anyhow!("insert ct_attr: {e}"))?;
    signed_attrs
        .insert(md_attr)
        .map_err(|e| anyhow::anyhow!("insert md_attr: {e}"))?;

    // 3. Sign the canonical DER-encoded SET OF Attribute (`0x31 ...`) with RSA-SHA256
    let signed_attrs_der = signed_attrs
        .to_der()
        .map_err(|e| anyhow::anyhow!("DER-encode signedAttrs: {e}"))?;
    let signing_key = SigningKey::<sha2::Sha256>::new(rsa_key.clone());
    let sig = signing_key.sign(&signed_attrs_der);
    let sig_os = OctetString::new(sig.to_vec())
        .map_err(|e| anyhow::anyhow!("Signature OctetString: {e}"))?;

    // 4. Assemble SignerInfo + SignedData + ContentInfo
    let sid = SignerIdentifier::IssuerAndSerialNumber(IssuerAndSerialNumber {
        issuer: leaf.tbs_certificate().issuer().clone(),
        serial_number: leaf.tbs_certificate().serial_number().clone(),
    });
    let signer_info = SignerInfo {
        version: CmsVersion::V1,
        sid,
        digest_alg: sha256_alg.clone(),
        signed_attrs: Some(signed_attrs),
        signature_algorithm: rsa_alg,
        signature: sig_os,
        unsigned_attrs: None,
    };

    let mut digest_algs = SetOfVec::new();
    digest_algs
        .insert(sha256_alg)
        .map_err(|e| anyhow::anyhow!("insert digest_alg: {e}"))?;

    let cert_choices: Vec<CertificateChoices> = cert_chain
        .iter()
        .cloned()
        .map(CertificateChoices::Certificate)
        .collect();
    let cert_set = CertificateSet::try_from(cert_choices)
        .map_err(|e| anyhow::anyhow!("CertificateSet: {e}"))?;
    let signer_infos = SignerInfos::try_from(vec![signer_info])
        .map_err(|e| anyhow::anyhow!("SignerInfos: {e}"))?;

    let signed_data = SignedData {
        version: CmsVersion::V1,
        digest_algorithms: digest_algs,
        encap_content_info: EncapsulatedContentInfo {
            econtent_type: OID_ID_DATA,
            econtent: None,
        },
        certificates: Some(cert_set),
        crls: None,
        signer_infos,
    };

    let content_info = ContentInfo {
        content_type: OID_SIGNED_DATA,
        content: Any::encode_from(&signed_data)
            .map_err(|e| anyhow::anyhow!("encode SignedData: {e}"))?,
    };
    content_info
        .to_der()
        .map_err(|e| anyhow::anyhow!("DER-encode ContentInfo: {e}"))
}

/// Cryptographically signs `pdf_bytes` with a PKCS#12 (`.pfx` / `.p12`) certificate in
/// **100% pure Rust** (works on Windows, macOS, and Linux with zero external `openssl` binary).
pub fn sign_pdf_with_pkcs12(
    pdf_bytes: &[u8],
    p12_path: &Path,
    passphrase: &str,
    signer_name: &str,
    reason: &str,
) -> Result<Vec<u8>> {
    use der::Decode;
    use rsa::pkcs8::DecodePrivateKey;

    let p12_bytes = std::fs::read(p12_path)
        .with_context(|| format!("Failed to read PKCS#12 file '{}'", p12_path.display()))?;
    let keystore = p12_keystore::KeyStore::from_pkcs12(
        &p12_bytes,
        passphrase,
        p12_keystore::Pkcs12ImportPolicy::default(),
    )
    .map_err(|e| anyhow::anyhow!("Failed to unlock PKCS#12 certificate (check passphrase): {e}"))?;

    let (_, key_chain) = keystore
        .private_key_chain()
        .context("PKCS#12 file does not contain a private key + certificate chain")?;

    let rsa_key = rsa::PrivateKey::from_pkcs8_der(key_chain.key().as_der())
        .map_err(|e| anyhow::anyhow!("Only RSA PKCS#8 private keys are currently supported ({e})"))?;

    let mut cert_chain = Vec::with_capacity(key_chain.certs().len());
    for c in key_chain.certs() {
        let parsed = x509_cert::Certificate::from_der(c.as_der())
            .map_err(|e| anyhow::anyhow!("Failed to parse X.509 certificate in PKCS#12: {e}"))?;
        cert_chain.push(parsed);
    }
    if cert_chain.is_empty() {
        anyhow::bail!("PKCS#12 private key has no associated X.509 certificate");
    }

    let mut ldoc = lopdf::Document::load_mem(pdf_bytes)
        .context("Failed to parse PDF for digital signing")?;
    if ldoc.is_encrypted() || ldoc.was_encrypted() {
        anyhow::bail!(
            "This PDF is password-protected. Remove the password first before signing."
        );
    }

    // Reserve fixed-width /ByteRange and 8192-byte /Contents hex slot inside a clean /Sig object
    const SIG_BYTES: usize = 8192;
    let br_placeholder = [
        Object::Integer(0),
        Object::Integer(1_000_000_000),
        Object::Integer(1_000_000_000),
        Object::Integer(1_000_000_000),
    ];

    let mut sig_dict = Dictionary::new();
    sig_dict.set("Type", Object::Name(b"Sig".to_vec()));
    sig_dict.set("Filter", Object::Name(b"Adobe.PPKLite".to_vec()));
    sig_dict.set("SubFilter", Object::Name(b"adbe.pkcs7.detached".to_vec()));
    sig_dict.set("ByteRange", Object::Array(br_placeholder.to_vec()));
    sig_dict.set(
        "Contents",
        Object::String(vec![0u8; SIG_BYTES], StringFormat::Hexadecimal),
    );
    let fallback_cn = key_chain
        .certs()
        .first()
        .map(|c| c.subject().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "MicroPDF Signer".to_string());
    let clean_signer = if signer_name.trim().is_empty() {
        fallback_cn.as_str()
    } else {
        signer_name.trim()
    };
    sig_dict.set(
        "Name",
        Object::String(clean_signer.as_bytes().to_vec(), StringFormat::Literal),
    );
    sig_dict.set(
        "M",
        Object::String(format_pdf_utc_now().into_bytes(), StringFormat::Literal),
    );
    if !reason.trim().is_empty() {
        sig_dict.set(
            "Reason",
            Object::String(reason.trim().as_bytes().to_vec(), StringFormat::Literal),
        );
    }
    let sig_id = ldoc.add_object(Object::Dictionary(sig_dict));

    // Count existing /Sig dictionaries so each signature field gets a unique /T name
    let existing_sigs = ldoc
        .objects
        .values()
        .filter(|obj| {
            obj.as_dict()
                .ok()
                .and_then(|d| d.get(b"Type").ok())
                .and_then(|t| t.as_name().ok())
                .is_some_and(|n| n == b"Sig")
        })
        .count();
    let field_name = format!("MicroPDF_Signature_{}", existing_sigs);

    // Attach invisible signature widget on page 1, preserving both direct and indirect /Annots,
    // /AcroForm, and /Fields objects.
    let pages = ldoc.get_pages();
    let p1_id = *pages.get(&1).context("PDF has no Page 1 for signature")?;
    let mut widget = Dictionary::new();
    widget.set("Type", Object::Name(b"Annot".to_vec()));
    widget.set("Subtype", Object::Name(b"Widget".to_vec()));
    widget.set("FT", Object::Name(b"Sig".to_vec()));
    widget.set(
        "T",
        Object::String(field_name.into_bytes(), StringFormat::Literal),
    );
    widget.set("V", Object::Reference(sig_id));
    widget.set("P", Object::Reference(p1_id));
    widget.set(
        "Rect",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(0),
        ]),
    );
    let widget_id = ldoc.add_object(Object::Dictionary(widget));

    // Preserve Page 1 /Annots whether stored inline as Array or indirectly as Reference
    let annots_ref = ldoc
        .get_object(p1_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| d.get(b"Annots").ok())
        .and_then(|o| o.as_reference().ok());
    if let Some(aid) = annots_ref {
        if let Ok(Object::Array(arr)) = ldoc.get_object_mut(aid) {
            arr.push(Object::Reference(widget_id));
        }
    } else if let Ok(Object::Dictionary(pdict)) = ldoc.get_object_mut(p1_id) {
        if let Ok(Object::Array(arr)) = pdict.get_mut(b"Annots") {
            arr.push(Object::Reference(widget_id));
        } else {
            pdict.set("Annots", Object::Array(vec![Object::Reference(widget_id)]));
        }
    }

    // Preserve /AcroForm (direct Dictionary OR indirect Reference) and /Fields (direct Array OR indirect Reference)
    if let Some(root_id) = ldoc.trailer.get(b"Root").ok().and_then(|o| o.as_reference().ok()) {
        enum AcroFormKind {
            Indirect(lopdf::ObjectId),
            Direct,
            Missing,
        }
        let af_kind = match ldoc
            .get_object(root_id)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .and_then(|d| d.get(b"AcroForm").ok())
        {
            Some(Object::Reference(id)) => AcroFormKind::Indirect(*id),
            Some(Object::Dictionary(_)) => AcroFormKind::Direct,
            _ => AcroFormKind::Missing,
        };
        match af_kind {
            AcroFormKind::Indirect(af_id) => {
                let fields_ref = ldoc
                    .get_object(af_id)
                    .ok()
                    .and_then(|o| o.as_dict().ok())
                    .and_then(|d| d.get(b"Fields").ok())
                    .and_then(|o| o.as_reference().ok());
                if let Some(fid) = fields_ref {
                    if let Ok(Object::Array(fields)) = ldoc.get_object_mut(fid) {
                        fields.push(Object::Reference(widget_id));
                    }
                    if let Ok(Object::Dictionary(af)) = ldoc.get_object_mut(af_id) {
                        af.set("SigFlags", Object::Integer(3));
                    }
                } else if let Ok(Object::Dictionary(af)) = ldoc.get_object_mut(af_id) {
                    if let Ok(Object::Array(fields)) = af.get_mut(b"Fields") {
                        fields.push(Object::Reference(widget_id));
                    } else {
                        af.set("Fields", Object::Array(vec![Object::Reference(widget_id)]));
                    }
                    af.set("SigFlags", Object::Integer(3));
                }
            }
            AcroFormKind::Direct => {
                let fields_ref = ldoc
                    .get_object(root_id)
                    .ok()
                    .and_then(|o| o.as_dict().ok())
                    .and_then(|d| d.get(b"AcroForm").ok())
                    .and_then(|o| o.as_dict().ok())
                    .and_then(|af| af.get(b"Fields").ok())
                    .and_then(|o| o.as_reference().ok());
                if let Some(fid) = fields_ref {
                    if let Ok(Object::Array(fields)) = ldoc.get_object_mut(fid) {
                        fields.push(Object::Reference(widget_id));
                    }
                    if let Ok(Object::Dictionary(root)) = ldoc.get_object_mut(root_id) {
                        if let Ok(Object::Dictionary(af)) = root.get_mut(b"AcroForm") {
                            af.set("SigFlags", Object::Integer(3));
                        }
                    }
                } else if let Ok(Object::Dictionary(root)) = ldoc.get_object_mut(root_id) {
                    if let Ok(Object::Dictionary(af)) = root.get_mut(b"AcroForm") {
                        if let Ok(Object::Array(fields)) = af.get_mut(b"Fields") {
                            fields.push(Object::Reference(widget_id));
                        } else {
                            af.set("Fields", Object::Array(vec![Object::Reference(widget_id)]));
                        }
                        af.set("SigFlags", Object::Integer(3));
                    }
                }
            }
            AcroFormKind::Missing => {
                let mut af = Dictionary::new();
                af.set("Fields", Object::Array(vec![Object::Reference(widget_id)]));
                af.set("SigFlags", Object::Integer(3));
                let af_id = ldoc.add_object(Object::Dictionary(af));
                if let Ok(Object::Dictionary(root)) = ldoc.get_object_mut(root_id) {
                    root.set("AcroForm", Object::Reference(af_id));
                }
            }
        }
    }

    // Serialize via append-only incremental update so any prior signatures remain 100% intact
    // (supports both classic ASCII xref tables and PDF 1.5+ Cross-Reference Streams).
    let had_existing_sigs = !inspect_pdf_signatures(pdf_bytes).is_empty();
    let mut edited_bytes = Vec::with_capacity(pdf_bytes.len() + SIG_BYTES * 2 + 1024);
    ldoc.save_to(&mut edited_bytes)?;
    let mut out = match build_incremental_pdf_update(pdf_bytes, &edited_bytes) {
        Ok(inc) => inc,
        Err(e) if had_existing_sigs => {
            anyhow::bail!(
                "Cannot counter-sign without invalidating existing digital signature(s): {e}"
            );
        }
        Err(_) => edited_bytes,
    };

    // Locate the LAST `<0000...>` /Contents hex token and `/ByteRange [0 1000000000 ...]`
    // (inside the newly appended signature revision).
    let zero_hex = vec![b'0'; SIG_BYTES * 2];
    let mut needle = Vec::with_capacity(zero_hex.len() + 2);
    needle.push(b'<');
    needle.extend_from_slice(&zero_hex);
    needle.push(b'>');

    let contents_pos = out
        .windows(needle.len())
        .rposition(|w| w == needle.as_slice())
        .context("Could not locate /Contents hex placeholder in serialized PDF")?;
    let contents_end = contents_pos + needle.len();

    let br_needle = b"[0 1000000000 1000000000 1000000000]";
    let br_pos = out
        .windows(br_needle.len())
        .rposition(|w| w == br_needle.as_slice())
        .context("Could not locate /ByteRange placeholder in serialized PDF")?;

    let tail_len = out.len() - contents_end;
    let br_actual = format!("[0 {} {} {}]", contents_pos, contents_end, tail_len);
    if br_actual.len() > br_needle.len() {
        anyhow::bail!("ByteRange formatted string exceeded placeholder width");
    }
    out[br_pos..br_pos + br_actual.len()].copy_from_slice(br_actual.as_bytes());
    for b in &mut out[br_pos + br_actual.len()..br_pos + br_needle.len()] {
        *b = b' ';
    }

    // Compute pure-Rust CMS SignedData detached signature over the exact ByteRange slices
    let mut to_sign = Vec::with_capacity(contents_pos + tail_len);
    to_sign.extend_from_slice(&out[..contents_pos]);
    to_sign.extend_from_slice(&out[contents_end..]);

    let der_sig = build_detached_cms_sha256_rsa(&to_sign, &rsa_key, &cert_chain)?;
    if der_sig.len() > SIG_BYTES {
        anyhow::bail!(
            "PKCS#7 signature ({} bytes) exceeds reserved {} byte slot",
            der_sig.len(),
            SIG_BYTES
        );
    }

    // Hex-encode DER signature into the `<...>` slot
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for (i, &byte) in der_sig.iter().enumerate() {
        out[contents_pos + 1 + i * 2] = HEX[(byte >> 4) as usize];
        out[contents_pos + 1 + i * 2 + 1] = HEX[(byte & 0x0F) as usize];
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::PdfEngine;
    use pdfium_render::prelude::*;

    fn make_sample_pdf_bytes(engine: &PdfEngine, text: &str) -> Vec<u8> {
        let pdfium = engine.pdfium().unwrap();
        let mut doc = pdfium.create_new_pdf().unwrap();
        let mut page = doc
            .pages_mut()
            .create_page_at_end(PdfPagePaperSize::a4())
            .unwrap();
        let font = doc.fonts_mut().helvetica();
        let mut tobj = PdfPageTextObject::new(&doc, text, font, PdfPoints::new(14.0)).unwrap();
        tobj.translate(PdfPoints::new(72.0), PdfPoints::new(720.0)).unwrap();
        page.objects_mut().add_text_object(tobj).unwrap();
        page.regenerate_content().unwrap();
        drop(page);
        doc.save_to_bytes().unwrap()
    }

    #[test]
    fn test_e1_metadata_edit_roundtrip() {
        let Ok(engine) = PdfEngine::new() else {
            return;
        };
        let raw = make_sample_pdf_bytes(&engine, "Metadata Test");
        let updated = update_document_metadata_bytes(
            &raw,
            "Annual Report 2026",
            "Azam",
            "Financial Summary",
            "finance, report, 2026",
        )
        .unwrap();
        let reloaded = engine.load_pdf_from_bytes_safe(updated).unwrap();
        let meta = reloaded.metadata();
        assert_eq!(
            meta.get(PdfDocumentMetadataTagType::Title).map(|t| t.value().to_string()),
            Some("Annual Report 2026".to_string())
        );
        assert_eq!(
            meta.get(PdfDocumentMetadataTagType::Author).map(|t| t.value().to_string()),
            Some("Azam".to_string())
        );
    }

    #[test]
    fn test_e3_aes256_encrypt_and_pdfium_unlock() {
        let Ok(engine) = PdfEngine::new() else {
            return;
        };
        let raw = make_sample_pdf_bytes(&engine, "Top Secret AES-256 Payload");
        let encrypted = encrypt_pdf_bytes_aes256(
            &raw,
            &PdfEncryptionOptions {
                user_password: "secret123".to_string(),
                owner_password: "owner456".to_string(),
                allow_print: true,
                allow_copy: false,
                allow_modify: false,
            },
        )
        .unwrap();

        // 0. Inspect raw /Encrypt dictionary to verify PDF 2.0 V=5 / R=6 / AESV3 / 256-bit
        let enc_doc = lopdf::Document::load_mem(&encrypted).unwrap();
        let enc_ref = enc_doc.trailer.get(b"Encrypt").unwrap().as_reference().unwrap();
        let enc_dict = enc_doc.get_object(enc_ref).unwrap().as_dict().unwrap();
        assert_eq!(enc_dict.get(b"V").unwrap().as_i64().unwrap(), 5);
        assert_eq!(enc_dict.get(b"R").unwrap().as_i64().unwrap(), 6);
        assert_eq!(enc_dict.get(b"Length").unwrap().as_i64().unwrap(), 256);
        let std_cf = enc_dict
            .get(b"CF")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"StdCF")
            .unwrap()
            .as_dict()
            .unwrap();
        assert_eq!(std_cf.get(b"CFM").unwrap().as_name().unwrap(), b"AESV3");

        // 1. Opening without password or with wrong password MUST fail
        assert!(
            engine.load_pdf_from_bytes_safe(encrypted.clone()).is_err(),
            "AES-256 encrypted PDF must reject empty password"
        );
        assert!(
            engine
                .pdfium()
                .unwrap()
                .load_pdf_from_byte_vec(encrypted.clone(), Some("wrongpass"))
                .is_err(),
            "AES-256 encrypted PDF must reject wrong password"
        );

        // 2. Opening WITH user password MUST succeed and preserve exact text
        let unlocked_user = engine
            .pdfium()
            .unwrap()
            .load_pdf_from_byte_vec(encrypted.clone(), Some("secret123"))
            .expect("AES-256 encrypted PDF must unlock with user password");
        let extracted_user = unlocked_user.pages().get(0).unwrap().text().unwrap().all();
        assert!(
            extracted_user.contains("Top Secret AES-256 Payload"),
            "Expected decrypted text (user pw), got: {extracted_user:?}"
        );

        // 3. Opening WITH owner password MUST also succeed and preserve exact text
        let unlocked_owner = engine
            .pdfium()
            .unwrap()
            .load_pdf_from_byte_vec(encrypted, Some("owner456"))
            .expect("AES-256 encrypted PDF must unlock with owner password");
        let extracted_owner = unlocked_owner.pages().get(0).unwrap().text().unwrap().all();
        assert!(
            extracted_owner.contains("Top Secret AES-256 Payload"),
            "Expected decrypted text (owner pw), got: {extracted_owner:?}"
        );
    }

    #[test]
    fn test_e4_pkcs12_sign_and_verify_signature() {
        let Ok(engine) = PdfEngine::new() else {
            return;
        };
        // Skip cleanly if openssl CLI is not installed on the test machine
        if std::process::Command::new("openssl").arg("version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("micropdf_p12_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let key = dir.join("key.pem");
        let cert = dir.join("cert.pem");
        let p12 = dir.join("signer.p12");

        let gen_out = std::process::Command::new("openssl")
            .args([
                "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                "-keyout", key.to_str().unwrap(),
                "-out", cert.to_str().unwrap(),
                "-days", "1",
                "-subj", "/CN=MicroPDF Test Signer",
            ])
            .output()
            .unwrap();
        assert!(gen_out.status.success(), "openssl req failed");

        let exp = std::process::Command::new("openssl")
            .args([
                "pkcs12", "-export",
                "-out", p12.to_str().unwrap(),
                "-inkey", key.to_str().unwrap(),
                "-in", cert.to_str().unwrap(),
                "-passout", "pass:testpass",
            ])
            .output()
            .unwrap();
        assert!(exp.status.success(), "openssl pkcs12 export failed");

        let raw = make_sample_pdf_bytes(&engine, "Signed Contract Document");

        // Wrong passphrase must fail cleanly
        assert!(
            sign_pdf_with_pkcs12(&raw, &p12, "wrongpass", "Azam", "Approved & Signed").is_err(),
            "Wrong PKCS#12 passphrase must return Err"
        );

        let signed = sign_pdf_with_pkcs12(
            &raw,
            &p12,
            "testpass",
            "Azam",
            "Approved & Signed",
        )
        .unwrap();

        let sigs = inspect_pdf_signatures(&signed);
        assert_eq!(sigs.len(), 1);
        assert_eq!(sigs[0].signer_name, "Azam");
        assert_eq!(sigs[0].reason, "Approved & Signed");
        assert!(sigs[0].byte_range_ok, "ByteRange & PKCS#7 Contents must be valid");
        assert!(sigs[0].covers_whole_file, "Signature must cover the whole PDF");
        assert_eq!(
            sigs[0].crypto_status,
            SignatureCryptoStatus::ValidSelfSigned,
            "Self-signed test cert must pass cryptographic RSA-SHA256 verification"
        );
        assert!(sigs[0].crypto_status.is_crypto_valid());

        // Tamper test: flip 1 byte inside the signed ByteRange (offset 12 is inside part1)
        let mut tampered = signed.clone();
        tampered[12] ^= 0x01;
        let tampered_sigs = inspect_pdf_signatures(&tampered);
        assert_eq!(tampered_sigs.len(), 1);
        assert!(
            matches!(tampered_sigs[0].crypto_status, SignatureCryptoStatus::Invalid(_)),
            "Tampered PDF must fail cryptographic verification, got: {:?}",
            tampered_sigs[0].crypto_status
        );
        assert!(!tampered_sigs[0].crypto_status.is_crypto_valid());

        // Incremental update preservation test: appending an incremental update must keep
        // the original signature cryptographically valid (covers_whole_file == false).
        let mut edited_doc = lopdf::Document::load_mem(&signed).unwrap();
        let mut info_dict = lopdf::Dictionary::new();
        info_dict.set("Title", lopdf::Object::string_literal("Post-Sign Note"));
        let info_id = edited_doc.add_object(lopdf::Object::Dictionary(info_dict));
        edited_doc.trailer.set("Info", lopdf::Object::Reference(info_id));
        let mut edited_bytes = Vec::new();
        edited_doc.save_to(&mut edited_bytes).unwrap();
        let inc_updated = build_incremental_pdf_update(&signed, &edited_bytes).unwrap();
        let inc_sigs = inspect_pdf_signatures(&inc_updated);
        assert_eq!(inc_sigs.len(), 1);
        assert!(
            inc_sigs[0].crypto_status.is_crypto_valid(),
            "Original signature must remain cryptographically valid after append-only incremental save, got: {:?}",
            inc_sigs[0].crypto_status
        );
        assert!(
            !inc_sigs[0].covers_whole_file,
            "Signature covers_whole_file should be false after subsequent incremental update"
        );

        // Reload in PDFium to verify the signed PDF renders cleanly
        let reloaded = engine.load_pdf_from_bytes_safe(signed).unwrap();
        assert!(reloaded.pages().get(0).unwrap().text().unwrap().all().contains("Signed Contract Document"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_random_owner_password_and_bangla_metadata() {
        let p1 = generate_random_owner_password().unwrap();
        let p2 = generate_random_owner_password().unwrap();
        assert_eq!(p1.len(), 32);
        assert_eq!(p2.len(), 32);
        assert_ne!(p1, p2, "OS-random owner passwords must be distinct");

        let mut doc = lopdf::Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let mut pdict = lopdf::Dictionary::new();
        pdict.set("Type", lopdf::Object::Name(b"Page".to_vec()));
        pdict.set("Parent", lopdf::Object::Reference(pages_id));
        pdict.set("MediaBox", lopdf::Object::Array(vec![0.into(), 0.into(), 595.into(), 842.into()]));
        let page_id = doc.add_object(lopdf::Object::Dictionary(pdict));
        let mut pages_dict = lopdf::Dictionary::new();
        pages_dict.set("Type", lopdf::Object::Name(b"Pages".to_vec()));
        pages_dict.set("Kids", lopdf::Object::Array(vec![page_id.into()]));
        pages_dict.set("Count", lopdf::Object::Integer(1));
        doc.objects.insert(pages_id, lopdf::Object::Dictionary(pages_dict));
        let mut cat = lopdf::Dictionary::new();
        cat.set("Type", lopdf::Object::Name(b"Catalog".to_vec()));
        cat.set("Pages", lopdf::Object::Reference(pages_id));
        let cat_id = doc.add_object(lopdf::Object::Dictionary(cat));
        doc.trailer.set("Root", lopdf::Object::Reference(cat_id));
        let mut raw = Vec::new();
        doc.save_to(&mut raw).unwrap();

        let updated = update_document_metadata_bytes(
            &raw,
            "বার্ষিক প্রতিবেদন ২০২৬",
            "আযম",
            "Annual Report",
            "বাংলা, finance",
        )
        .unwrap();
        let reloaded = lopdf::Document::load_mem(&updated).unwrap();
        let info_id = reloaded.trailer.get(b"Info").unwrap().as_reference().unwrap();
        let info = reloaded.get_object(info_id).unwrap().as_dict().unwrap();
        // Non-ASCII fields must be UTF-16BE with BOM (0xFE, 0xFF)
        if let Ok(lopdf::Object::String(title_bytes, _)) = info.get(b"Title") {
            assert!(title_bytes.starts_with(&[0xFE, 0xFF]), "Bangla title must use UTF-16BE BOM");
        } else {
            panic!("missing /Title in /Info");
        }
        // Normal save via embed_metadata_in_pdf_bytes(deep_clean=false) must preserve /Author & /Keywords
        let after_save = crate::engine::PdfEngine::embed_metadata_in_pdf_bytes(&updated, 0, &[], false).unwrap();
        let saved_doc = lopdf::Document::load_mem(&after_save).unwrap();
        let saved_info_id = saved_doc.trailer.get(b"Info").unwrap().as_reference().unwrap();
        let saved_info = saved_doc.get_object(saved_info_id).unwrap().as_dict().unwrap();
        assert!(saved_info.has(b"Author"), "normal save must preserve user-edited /Author");
        assert!(saved_info.has(b"Keywords"), "normal save must preserve user-edited /Keywords");
    }

    #[test]
    fn test_phase3_true_incremental_pdf_update_preserves_prefix_and_loads_in_pdfium() {
        let Ok(engine) = PdfEngine::new() else {
            return;
        };
        let orig_bytes = make_sample_pdf_bytes(&engine, "Original Page One");

        // Create edited version by adding a second page in PDFium
        let edited_bytes = {
            let mut doc = engine.load_pdf_from_bytes_safe(orig_bytes.clone()).unwrap();
            let mut p2 = doc
                .pages_mut()
                .create_page_at_end(PdfPagePaperSize::a4())
                .unwrap();
            let font = doc.fonts_mut().helvetica();
            let mut tobj =
                PdfPageTextObject::new(&doc, "Incremental Page Two", font, PdfPoints::new(14.0))
                    .unwrap();
            tobj.translate(PdfPoints::new(72.0), PdfPoints::new(720.0)).unwrap();
            p2.objects_mut().add_text_object(tobj).unwrap();
            doc.save_to_bytes().unwrap()
        };

        let inc_bytes = build_incremental_pdf_update(&orig_bytes, &edited_bytes).unwrap();

        // 1. Exact byte-for-byte prefix preservation (critical for prior digital signatures)
        assert!(
            inc_bytes.starts_with(&orig_bytes),
            "Incremental update MUST preserve original PDF bytes verbatim as a prefix"
        );
        assert!(inc_bytes.len() > orig_bytes.len());

        // 2. Appended trailer must contain /Prev and a second %%EOF
        let tail = String::from_utf8_lossy(&inc_bytes[orig_bytes.len()..]);
        assert!(tail.contains("/Prev"), "Appended trailer must contain /Prev");
        let eof_count = inc_bytes.windows(5).filter(|w| *w == b"%%EOF").count();
        assert!(eof_count >= 2, "Expected at least 2 %%EOF markers, got {eof_count}");

        // 3. Reloading the incremental PDF in PDFium must render both pages cleanly
        let reloaded = engine.load_pdf_from_bytes_safe(inc_bytes).unwrap();
        assert_eq!(reloaded.pages().len(), 2);
        let p1_txt = reloaded.pages().get(0).unwrap().text().unwrap().all();
        let p2_txt = reloaded.pages().get(1).unwrap().text().unwrap().all();
        assert!(p1_txt.contains("Original Page One"), "got p1: {p1_txt:?}");
        assert!(p2_txt.contains("Incremental Page Two"), "got p2: {p2_txt:?}");
    }
}

#[cfg(test)]
mod v199_security_tests {
    use super::*;
    use crate::engine::PdfEngine;
    use pdfium_render::prelude::*;

    #[test]
    fn test_v199_signature_gap_injection_honest_labels_and_multisign() {
        let Ok(engine) = PdfEngine::new() else {
            return;
        };
        if std::process::Command::new("openssl").arg("version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("micropdf_v199_sig_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let key = dir.join("key.pem");
        let cert = dir.join("cert.pem");
        let p12 = dir.join("signer.p12");
        assert!(std::process::Command::new("openssl")
            .args([
                "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                "-keyout", key.to_str().unwrap(),
                "-out", cert.to_str().unwrap(),
                "-days", "1",
                "-subj", "/CN=Test Signer",
            ])
            .output()
            .unwrap()
            .status
            .success());
        assert!(std::process::Command::new("openssl")
            .args([
                "pkcs12", "-export",
                "-out", p12.to_str().unwrap(),
                "-inkey", key.to_str().unwrap(),
                "-in", cert.to_str().unwrap(),
                "-passout", "pass:pw123",
            ])
            .output()
            .unwrap()
            .status
            .success());

        // Build a PDF with a DIRECT /AcroForm dict and an INDIRECT /Annots array
        let base_pdf = {
            let mut doc = engine.pdfium().unwrap().create_new_pdf().unwrap();
            let font = doc.fonts_mut().helvetica();
            let mut page = doc.pages_mut().create_page_at_end(pdfium_render::prelude::PdfPagePaperSize::a4()).unwrap();
            let mut txt = pdfium_render::prelude::PdfPageTextObject::new(
                &doc,
                "Multi-sign Contract",
                font,
                pdfium_render::prelude::PdfPoints::new(14.0),
            )
            .unwrap();
            txt.translate(
                pdfium_render::prelude::PdfPoints::new(50.0),
                pdfium_render::prelude::PdfPoints::new(720.0),
            )
            .unwrap();
            page.objects_mut().add_text_object(txt).unwrap();
            let raw = doc.save_to_bytes().unwrap();

            let mut ldoc = lopdf::Document::load_mem(&raw).unwrap();
            let p1_id = *ldoc.get_pages().get(&1).unwrap();
            let existing_annot = ldoc.add_object(lopdf::Object::Dictionary({
                let mut d = lopdf::Dictionary::new();
                d.set("Type", lopdf::Object::Name(b"Annot".to_vec()));
                d.set("Subtype", lopdf::Object::Name(b"Text".to_vec()));
                d.set("Contents", lopdf::Object::string_literal("Existing note"));
                d.set("Rect", lopdf::Object::Array(vec![10.into(), 10.into(), 30.into(), 30.into()]));
                d
            }));
            let annots_arr_id = ldoc.add_object(lopdf::Object::Array(vec![existing_annot.into()]));
            if let Ok(lopdf::Object::Dictionary(pdict)) = ldoc.get_object_mut(p1_id) {
                pdict.set("Annots", lopdf::Object::Reference(annots_arr_id));
            }
            let existing_field = ldoc.add_object(lopdf::Object::Dictionary({
                let mut d = lopdf::Dictionary::new();
                d.set("FT", lopdf::Object::Name(b"Tx".to_vec()));
                d.set("T", lopdf::Object::string_literal("ExistingField"));
                d
            }));
            let root_id = ldoc.trailer.get(b"Root").unwrap().as_reference().unwrap();
            if let Ok(lopdf::Object::Dictionary(root)) = ldoc.get_object_mut(root_id) {
                let mut af = lopdf::Dictionary::new();
                af.set("Fields", lopdf::Object::Array(vec![existing_field.into()]));
                root.set("AcroForm", lopdf::Object::Dictionary(af));
            }
            let mut out = Vec::new();
            ldoc.save_to(&mut out).unwrap();
            out
        };

        // 1. First signature: must preserve direct /AcroForm field, indirect /Annots, set /M, and use honest label
        let signed1 = sign_pdf_with_pkcs12(&base_pdf, &p12, "pw123", "Signer One", "First").unwrap();
        let sigs1 = inspect_pdf_signatures(&signed1);
        assert_eq!(sigs1.len(), 1);
        assert!(sigs1[0].byte_range_ok);
        assert!(sigs1[0].covers_whole_file);
        assert!(sigs1[0].crypto_status.is_crypto_valid());
        assert!(sigs1[0].date.starts_with("D:"), "Signing /M timestamp must be set, got: {:?}", sigs1[0].date);
        let lbl = sigs1[0].crypto_status.status_label(sigs1[0].covers_whole_file);
        assert!(lbl.contains("Intact") && lbl.contains("identity not verified"), "Label must be honest: {lbl}");

        // Verify existing indirect /Annots note and direct /AcroForm field were preserved
        let ldoc1 = lopdf::Document::load_mem(&signed1).unwrap();
        let p1_id = *ldoc1.get_pages().get(&1).unwrap();
        let p1_annots = ldoc1.get_object(p1_id).unwrap().as_dict().unwrap().get(b"Annots").unwrap();
        let annots_arr = match p1_annots {
            lopdf::Object::Reference(id) => ldoc1.get_object(*id).unwrap().as_array().unwrap(),
            lopdf::Object::Array(a) => a,
            _ => panic!("unexpected Annots type"),
        };
        assert!(annots_arr.len() >= 2, "Indirect /Annots must preserve existing note + add signature widget");

        // 2. Multi-signing: adding a 2nd signature must keep BOTH signatures cryptographically valid!
        let signed2 = sign_pdf_with_pkcs12(&signed1, &p12, "pw123", "Signer Two", "Second").unwrap();
        let sigs2 = inspect_pdf_signatures(&signed2);
        assert_eq!(sigs2.len(), 2, "Multi-signed PDF must contain 2 signatures");
        assert!(sigs2.iter().all(|s| s.byte_range_ok && s.crypto_status.is_crypto_valid()),
            "Both signatures must remain cryptographically valid after multi-signing: {:?}", sigs2);

        // 3. ByteRange gap-injection test: non-hex content inside the excluded gap MUST be rejected
        assert!(!byte_range_gap_matches_contents(
            b"<30820100> % PAY 999999999 TO MALLORY",
            &[0x30, 0x82, 0x01, 0x00]
        ));
        assert!(byte_range_gap_matches_contents(
            b"<308201000000>",
            &[0x30, 0x82, 0x01, 0x00]
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_pdf15_xref_stream_incremental_update_preserves_prefix_and_loads_in_pdfium() {
        let engine = crate::engine::PdfEngine::new().unwrap();
        let dir = std::env::temp_dir().join("micropdf_pdf15_xref_inc_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src_pdf = dir.join("base.pdf");
        engine.create_sample_pdf(&src_pdf, 2).unwrap();

        // Re-save base PDF as a genuine PDF 1.5+ Cross-Reference Stream document
        let orig_bytes = {
            let mut ldoc = lopdf::Document::load(&src_pdf).unwrap();
            ldoc.version = "1.5".to_string();
            ldoc.reference_table.cross_reference_type = lopdf::xref::XrefType::CrossReferenceStream;
            let mut out = Vec::new();
            ldoc.save_modern(&mut out).unwrap();
            out
        };
        let check_orig = lopdf::Document::load_mem(&orig_bytes).unwrap();
        assert!(
            matches!(
                check_orig.reference_table.cross_reference_type,
                lopdf::xref::XrefType::CrossReferenceStream
            ),
            "Fixture must use PDF 1.5+ CrossReferenceStream"
        );

        // Edit the PDF (add an /Info title)
        let edited_bytes = {
            let mut ldoc = lopdf::Document::load_mem(&orig_bytes).unwrap();
            let mut info_dict = lopdf::Dictionary::new();
            info_dict.set(
                "Title",
                lopdf::Object::string_literal("PDF 1.5 XRef Stream Incremental Test"),
            );
            let info_id = ldoc.add_object(lopdf::Object::Dictionary(info_dict));
            ldoc.trailer.set("Info", lopdf::Object::Reference(info_id));
            let mut out = Vec::new();
            ldoc.save_modern(&mut out).unwrap();
            out
        };

        let inc_bytes = build_incremental_pdf_update(&orig_bytes, &edited_bytes).unwrap();
        assert!(
            inc_bytes.len() > orig_bytes.len(),
            "Incremental update must append bytes after original PDF"
        );
        assert_eq!(
            &inc_bytes[..orig_bytes.len()],
            orig_bytes.as_slice(),
            "Original PDF 1.5+ prefix bytes must remain 100% verbatim"
        );

        // Verify lopdf parses the incrementally-updated XRef-stream PDF cleanly and sees new /Info
        let reloaded = lopdf::Document::load_mem(&inc_bytes).unwrap();
        assert!(matches!(
            reloaded.reference_table.cross_reference_type,
            lopdf::xref::XrefType::CrossReferenceStream
        ));
        assert_eq!(reloaded.get_pages().len(), 2);
        let info_ref = reloaded.trailer.get(b"Info").unwrap().as_reference().unwrap();
        let title = reloaded
            .get_object(info_ref)
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"Title")
            .unwrap()
            .as_str()
            .unwrap();
        assert_eq!(title, b"PDF 1.5 XRef Stream Incremental Test");

        // Verify PDFium loads and renders all pages cleanly from the XRef-stream incremental PDF
        let pdoc = engine.load_pdf_from_bytes_safe(inc_bytes).unwrap();
        assert_eq!(pdoc.pages().len(), 2);
        let page0 = pdoc.pages().get(0).unwrap();
        let bmp = page0
            .render_with_config(&PdfRenderConfig::new().set_target_width(200))
            .unwrap();
        assert!(bmp.width() > 0 && bmp.height() > 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_pdf15_xref_stream_sign_and_countersign_both_valid() {
        let engine = crate::engine::PdfEngine::new().unwrap();
        let dir = std::env::temp_dir().join("micropdf_pdf15_xref_countersign_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let key_path = dir.join("signer.key");
        let cert_path = dir.join("signer.crt");
        let p12_path = dir.join("signer.p12");
        let gen_res = std::process::Command::new("openssl")
            .args([
                "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                "-keyout", key_path.to_str().unwrap(),
                "-out", cert_path.to_str().unwrap(),
                "-days", "30",
                "-subj", "/CN=XRefStream Test Signer/O=MicroPDF",
            ])
            .output();
        let Ok(gen_out) = gen_res else {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        if !gen_out.status.success() {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let exp = std::process::Command::new("openssl")
            .args([
                "pkcs12", "-export",
                "-inkey", key_path.to_str().unwrap(),
                "-in", cert_path.to_str().unwrap(),
                "-out", p12_path.to_str().unwrap(),
                "-passout", "pass:pw123",
            ])
            .output()
            .unwrap();
        assert!(exp.status.success());

        let src_pdf = dir.join("doc.pdf");
        engine.create_sample_pdf(&src_pdf, 2).unwrap();
        let base_xref_stream_pdf = {
            let mut ldoc = lopdf::Document::load(&src_pdf).unwrap();
            ldoc.version = "1.5".to_string();
            ldoc.reference_table.cross_reference_type = lopdf::xref::XrefType::CrossReferenceStream;
            let mut out = Vec::new();
            ldoc.save_modern(&mut out).unwrap();
            out
        };

        // 1. Sign PDF 1.5+ Cross-Reference Stream document
        let signed1 = sign_pdf_with_pkcs12(
            &base_xref_stream_pdf,
            &p12_path,
            "pw123",
            "First Signer",
            "Initial Approval",
        )
        .unwrap();
        assert_eq!(&signed1[..base_xref_stream_pdf.len()], base_xref_stream_pdf.as_slice());
        let sigs1 = inspect_pdf_signatures(&signed1);
        assert_eq!(sigs1.len(), 1);
        assert!(sigs1[0].byte_range_ok && sigs1[0].covers_whole_file && sigs1[0].crypto_status.is_crypto_valid());

        // 2. Counter-sign the PDF 1.5+ Cross-Reference Stream document — BOTH signatures must stay valid!
        let signed2 = sign_pdf_with_pkcs12(
            &signed1,
            &p12_path,
            "pw123",
            "Second Signer",
            "Counter-Signature",
        )
        .unwrap();
        assert_eq!(&signed2[..signed1.len()], signed1.as_slice());
        let sigs2 = inspect_pdf_signatures(&signed2);
        assert_eq!(sigs2.len(), 2, "Expected 2 signatures on counter-signed PDF 1.5+ file");
        assert!(
            sigs2.iter().all(|s| s.byte_range_ok && s.crypto_status.is_crypto_valid()),
            "Both signatures must verify cryptographically on PDF 1.5+ XRef-stream file: {:?}",
            sigs2
        );
        assert!(sigs2.iter().any(|s| s.covers_whole_file));
        assert!(sigs2.iter().any(|s| !s.covers_whole_file));

        // 3. PDFium must load and render the counter-signed PDF 1.5+ file cleanly
        let pdoc = engine.load_pdf_from_bytes_safe(signed2).unwrap();
        assert_eq!(pdoc.pages().len(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

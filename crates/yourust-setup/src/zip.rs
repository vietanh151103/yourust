//! Embedded installer payload trailer and minimal ZIP extractor (Store + Deflate).

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::sha256::{crc32, sha256_bytes};

pub const TRAILER_MAGIC: &[u8; 8] = b"YRSTINST";
pub const TRAILER_LEN: usize = 8 + 8 + 8 + 32;

const LOCAL_FILE_HEADER_SIG: u32 = 0x0403_4b50;
const CENTRAL_DIR_HEADER_SIG: u32 = 0x0201_4b50;
const EOCD_SIG: u32 = 0x0605_4b50;
const METHOD_STORE: u16 = 0;
const METHOD_DEFLATE: u16 = 8;

fn le_u16(slice: &[u8]) -> Result<u16, String> {
    let arr: [u8; 2] = slice
        .try_into()
        .map_err(|_| "unexpected end of ZIP header (u16)".to_owned())?;
    Ok(u16::from_le_bytes(arr))
}

fn le_u32(slice: &[u8]) -> Result<u32, String> {
    let arr: [u8; 4] = slice
        .try_into()
        .map_err(|_| "unexpected end of ZIP header (u32)".to_owned())?;
    Ok(u32::from_le_bytes(arr))
}

fn le_u64(slice: &[u8]) -> Result<u64, String> {
    let arr: [u8; 8] = slice
        .try_into()
        .map_err(|_| "unexpected end of ZIP header (u64)".to_owned())?;
    Ok(u64::from_le_bytes(arr))
}

/// Validates the trailing `YRSTINST` footer on the installer executable and returns
/// `(stub_end_offset, zip_payload_slice)`.
pub fn read_embedded_payload(exe_bytes: &[u8]) -> Result<(usize, &[u8]), String> {
    if exe_bytes.len() < TRAILER_LEN {
        return Err("file cài đặt không chứa dữ liệu nhúng hợp lệ".to_owned());
    }
    let footer_start = exe_bytes.len() - TRAILER_LEN;
    let footer = &exe_bytes[footer_start..];
    if &footer[0..8] != TRAILER_MAGIC {
        return Err("thiếu chữ ký gói cài đặt YRSTINST".to_owned());
    }
    let payload_offset_u64 = le_u64(&footer[8..16])?;
    let payload_len_u64 = le_u64(&footer[16..24])?;
    let payload_offset = usize::try_from(payload_offset_u64)
        .map_err(|_| "offset payload không hợp lệ".to_owned())?;
    let payload_len = usize::try_from(payload_len_u64)
        .map_err(|_| "kích thước payload không hợp lệ".to_owned())?;
    let payload_end = payload_offset
        .checked_add(payload_len)
        .ok_or_else(|| "tràn kích thước payload".to_owned())?;
    if payload_end != footer_start || payload_len == 0 {
        return Err("kích thước payload cài đặt không khớp".to_owned());
    }
    let payload = &exe_bytes[payload_offset..payload_end];
    let actual_sha = sha256_bytes(payload);
    if actual_sha != footer[24..56] {
        return Err("gói cài đặt bị hỏng (SHA-256 không khớp)".to_owned());
    }
    Ok((payload_offset, payload))
}

/// Rejects absolute paths, drive prefixes, backslashes-only traversal, and `..` components.
fn sanitize_relative_path(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() || raw.contains('\0') {
        return Err("tên tệp rỗng trong gói ZIP".to_owned());
    }
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(format!("đường dẫn tuyệt đối không hợp lệ: {raw}"));
    }
    let mut clean = PathBuf::new();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains(':') {
            return Err(format!("đường dẫn không an toàn trong ZIP: {raw}"));
        }
        let candidate = Path::new(seg);
        let mut comps = candidate.components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(part)), None) => clean.push(part),
            _ => return Err(format!("tên tệp không hợp lệ trong ZIP: {raw}")),
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(format!("tên tệp không hợp lệ trong ZIP: {raw}"));
    }
    Ok(clean)
}

fn find_eocd(zip: &[u8]) -> Result<usize, String> {
    if zip.len() < 22 {
        return Err("dữ liệu ZIP quá ngắn".to_owned());
    }
    let min_pos = zip.len().saturating_sub(22 + usize::from(u16::MAX));
    let mut pos = zip.len() - 22;
    loop {
        if zip[pos..pos + 4] == EOCD_SIG.to_le_bytes() {
            let comment_len = usize::from(le_u16(&zip[pos + 20..pos + 22])?);
            if pos + 22 + comment_len == zip.len() {
                return Ok(pos);
            }
        }
        if pos == min_pos {
            break;
        }
        pos -= 1;
    }
    Err("không tìm thấy End of Central Directory trong ZIP".to_owned())
}

/// Extracts all file entries from `zip_bytes` into `dest_dir`, verifying CRC-32 for every file.
pub fn extract_zip(zip_bytes: &[u8], dest_dir: &Path) -> Result<Vec<PathBuf>, String> {
    fs::create_dir_all(dest_dir)
        .map_err(|e| format!("không tạo được thư mục cài đặt {}: {e}", dest_dir.display()))?;

    let eocd = find_eocd(zip_bytes)?;
    let total_entries = usize::from(le_u16(&zip_bytes[eocd + 10..eocd + 12])?);
    let cd_size = usize::try_from(le_u32(&zip_bytes[eocd + 12..eocd + 16])?)
        .map_err(|_| "central directory size overflow".to_owned())?;
    let cd_offset = usize::try_from(le_u32(&zip_bytes[eocd + 16..eocd + 20])?)
        .map_err(|_| "central directory offset overflow".to_owned())?;
    let cd_end = cd_offset
        .checked_add(cd_size)
        .filter(|&end| end <= eocd)
        .ok_or_else(|| "central directory vượt quá phạm vi ZIP".to_owned())?;

    let mut extracted = Vec::with_capacity(total_entries);
    let mut cursor = cd_offset;
    for _ in 0..total_entries {
        if cursor + 46 > cd_end {
            return Err("mục central directory bị cắt".to_owned());
        }
        let cd_sig = le_u32(&zip_bytes[cursor..cursor + 4])?;
        if cd_sig != CENTRAL_DIR_HEADER_SIG {
            return Err("chữ ký central directory không hợp lệ".to_owned());
        }
        let flags = le_u16(&zip_bytes[cursor + 8..cursor + 10])?;
        if (flags & 0x0001) != 0 {
            return Err("không hỗ trợ tệp ZIP mã hóa".to_owned());
        }
        let method = le_u16(&zip_bytes[cursor + 10..cursor + 12])?;
        let expected_crc = le_u32(&zip_bytes[cursor + 16..cursor + 20])?;
        let comp_size = usize::try_from(le_u32(&zip_bytes[cursor + 20..cursor + 24])?)
            .map_err(|_| "kích thước nén vượt giới hạn".to_owned())?;
        let uncomp_size = usize::try_from(le_u32(&zip_bytes[cursor + 24..cursor + 28])?)
            .map_err(|_| "kích thước giải nén vượt giới hạn".to_owned())?;
        let name_len = usize::from(le_u16(&zip_bytes[cursor + 28..cursor + 30])?);
        let extra_len = usize::from(le_u16(&zip_bytes[cursor + 30..cursor + 32])?);
        let comment_len = usize::from(le_u16(&zip_bytes[cursor + 32..cursor + 34])?);
        let local_offset = usize::try_from(le_u32(&zip_bytes[cursor + 42..cursor + 46])?)
            .map_err(|_| "local header offset vượt giới hạn".to_owned())?;

        let name_start = cursor + 46;
        let name_end = name_start + name_len;
        let next_cd = name_end + extra_len + comment_len;
        if next_cd > cd_end {
            return Err("độ dài tên tệp central directory vượt giới hạn".to_owned());
        }
        let raw_name = std::str::from_utf8(&zip_bytes[name_start..name_end])
            .map_err(|_| "tên tệp trong ZIP không phải UTF-8".to_owned())?;
        cursor = next_cd;

        if raw_name.ends_with('/') || raw_name.ends_with('\\') {
            continue;
        }
        let rel_path = sanitize_relative_path(raw_name)?;
        let out_path = dest_dir.join(&rel_path);

        if local_offset + 30 > zip_bytes.len() {
            return Err(format!("local header bị cắt cho {raw_name}"));
        }
        if le_u32(&zip_bytes[local_offset..local_offset + 4])? != LOCAL_FILE_HEADER_SIG {
            return Err(format!("chữ ký local header sai cho {raw_name}"));
        }
        let local_name_len = usize::from(le_u16(&zip_bytes[local_offset + 26..local_offset + 28])?);
        let local_extra_len =
            usize::from(le_u16(&zip_bytes[local_offset + 28..local_offset + 30])?);
        let data_start = local_offset + 30 + local_name_len + local_extra_len;
        let data_end = data_start
            .checked_add(comp_size)
            .filter(|&end| end <= cd_offset)
            .ok_or_else(|| format!("dữ liệu nén bị cắt cho {raw_name}"))?;
        let compressed = &zip_bytes[data_start..data_end];

        let decoded: Vec<u8> = match method {
            METHOD_STORE => compressed.to_vec(),
            METHOD_DEFLATE => miniz_oxide::inflate::decompress_to_vec(compressed)
                .map_err(|e| format!("giải nén {raw_name} thất bại: {e:?}"))?,
            other => {
                return Err(format!(
                    "phương thức nén ZIP không hỗ trợ ({other}) cho {raw_name}"
                ))
            }
        };
        if decoded.len() != uncomp_size {
            return Err(format!(
                "kích thước giải nén của {raw_name} không khớp ({} != {uncomp_size})",
                decoded.len()
            ));
        }
        if crc32(&decoded) != expected_crc {
            return Err(format!("kiểm tra CRC-32 thất bại cho {raw_name}"));
        }

        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("không tạo được thư mục {}: {e}", parent.display()))?;
        }
        fs::write(&out_path, &decoded)
            .map_err(|e| format!("không ghi được tệp {}: {e}", out_path.display()))?;
        extracted.push(out_path);
    }

    Ok(extracted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_test_zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        struct CdMeta<'a> {
            name: &'a str,
            method: u16,
            crc: u32,
            comp_size: u32,
            uncomp_size: u32,
            local_offset: u32,
        }
        let mut cd = Vec::new();
        for &(name, raw, deflate) in entries {
            let crc = crc32(raw);
            let (method, data) = if deflate {
                (
                    METHOD_DEFLATE,
                    miniz_oxide::deflate::compress_to_vec(raw, 6),
                )
            } else {
                (METHOD_STORE, raw.to_vec())
            };
            let local_offset = out.len() as u32;
            let comp_size = data.len() as u32;
            let uncomp_size = raw.len() as u32;
            let name_bytes = name.as_bytes();

            out.extend_from_slice(&LOCAL_FILE_HEADER_SIG.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&comp_size.to_le_bytes());
            out.extend_from_slice(&uncomp_size.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(&data);

            cd.push(CdMeta {
                name,
                method,
                crc,
                comp_size,
                uncomp_size,
                local_offset,
            });
        }

        let cd_offset = out.len() as u32;
        for m in &cd {
            let name_bytes = m.name.as_bytes();
            out.extend_from_slice(&CENTRAL_DIR_HEADER_SIG.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&m.method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&m.crc.to_le_bytes());
            out.extend_from_slice(&m.comp_size.to_le_bytes());
            out.extend_from_slice(&m.uncomp_size.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&m.local_offset.to_le_bytes());
            out.extend_from_slice(name_bytes);
        }
        let cd_size = (out.len() as u32) - cd_offset;
        let count = cd.len() as u16;
        out.extend_from_slice(&EOCD_SIG.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn reads_and_verifies_embedded_footer_and_rejects_corruption() {
        let stub = b"FAKE_STUB_EXE";
        let payload = b"ZIP_BYTES_HERE";
        let mut image = Vec::new();
        image.extend_from_slice(stub);
        image.extend_from_slice(payload);
        image.extend_from_slice(TRAILER_MAGIC);
        image.extend_from_slice(&(stub.len() as u64).to_le_bytes());
        image.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        image.extend_from_slice(&sha256_bytes(payload));

        let (offset, extracted) = read_embedded_payload(&image).expect("valid payload");
        assert_eq!(offset, stub.len());
        assert_eq!(extracted, payload);

        let mut corrupted = image.clone();
        corrupted[stub.len()] ^= 0xFF;
        assert!(read_embedded_payload(&corrupted).is_err());
    }

    #[test]
    fn extracts_stored_and_deflated_zip_entries_and_verifies_crc() {
        let zip = build_test_zip(&[
            ("hello.txt", b"stored payload", false),
            (
                "sub/lyrics.txt",
                b"deflated payload repeated repeated repeated",
                true,
            ),
        ]);
        let dir = std::env::temp_dir().join(format!("yourust-setup-zip-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let files = extract_zip(&zip, &dir).expect("extract zip");
        assert_eq!(files.len(), 2);
        assert_eq!(
            fs::read_to_string(dir.join("hello.txt")).expect("read stored hello.txt"),
            "stored payload"
        );
        assert_eq!(
            fs::read_to_string(dir.join("sub").join("lyrics.txt"))
                .expect("read deflated lyrics.txt"),
            "deflated payload repeated repeated repeated"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_path_traversal_entries_in_zip() {
        let zip = build_test_zip(&[("../evil.txt", b"nope", false)]);
        let dir = std::env::temp_dir().join(format!("yourust-setup-evil-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let res = extract_zip(&zip, &dir);
        assert!(res.is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}

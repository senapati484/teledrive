//! Explorer product and file description. Binary resource layout is documented
//! at https://learn.microsoft.com/windows/win32/menurc/vs-versioninfo.

fn align(data: &mut Vec<u8>) {
    data.resize(data.len().next_multiple_of(4), 0);
}
fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain(Some(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}
fn block(name: &str, kind: u16, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let mut data = vec![0u8; 2];
    let length = value.len() / if kind == 1 { 2 } else { 1 };
    data.extend_from_slice(&(length as u16).to_le_bytes());
    data.extend_from_slice(&kind.to_le_bytes());
    data.extend_from_slice(&utf16(name));
    align(&mut data);
    data.extend_from_slice(value);
    for child in children {
        align(&mut data);
        data.extend_from_slice(child);
    }
    let total = u16::try_from(data.len()).expect("short version resource");
    data[..2].copy_from_slice(&total.to_le_bytes());
    data
}
pub(crate) fn payload(major: u16, minor: u16, patch: u16) -> Vec<u8> {
    let ms = (u32::from(major) << 16) | u32::from(minor);
    let ls = u32::from(patch) << 16;
    // VS_FIXEDFILEINFO: signature, format, file/product versions, valid
    // flags mask, flags, NT+Win32, application, subtype, file date.
    let fixed: Vec<_> = [
        0xfeef04bd_u32,
        0x10000,
        ms,
        ls,
        ms,
        ls,
        0x3f,
        0,
        0x40004,
        1,
        0,
        0,
        0,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let version = format!("{major}.{minor}.{patch}");
    let strings: Vec<_> = [
        ("FileDescription", "RE-TeleDrive"),
        ("ProductName", "RE-TeleDrive"),
        ("InternalName", "re-teledrive-native"),
        ("OriginalFilename", "re-teledrive-native.exe"),
        ("FileVersion", &version),
        ("ProductVersion", &version),
    ]
    .into_iter()
    .map(|(key, value)| block(key, 1, &utf16(value), &[]))
    .collect();
    let file_info = block(
        "StringFileInfo",
        1,
        &[],
        &[block("040904B0", 1, &[], &strings)],
    );
    let translations = block(
        "VarFileInfo",
        1,
        &[],
        &[block("Translation", 0, &[0x09, 0x04, 0xb0, 0x04], &[])],
    );
    block("VS_VERSION_INFO", 0, &fixed, &[file_info, translations])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resource_uses_utf16_literal_and_binary_fixed_value_lengths() {
        let info = payload(0, 1, 0);
        assert_eq!(
            info.len(),
            usize::from(u16::from_le_bytes(info[0..2].try_into().unwrap()))
        );
        assert_eq!(&info[2..6], &[52, 0, 0, 0]);
        assert_eq!(&info[40..44], &0xfeef04bd_u32.to_le_bytes());
        assert!(
            info.windows(utf16("RE-TeleDrive").len())
                .any(|v| v == utf16("RE-TeleDrive"))
        );
        assert!(
            info.windows(utf16("OriginalFilename").len())
                .any(|v| v == utf16("OriginalFilename"))
        );
    }
}

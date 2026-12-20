//! Portable encoder for the ordinal Win32 icon resource directory.
//! https://learn.microsoft.com/windows/win32/menurc/resource-file-formats

const GROUP_ID: u16 = 101;
const SIZES: [u32; 10] = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}
fn u32_at(bytes: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?)).ok()
}

pub(crate) fn append_resource(
    output: &mut Vec<u8>,
    kind: u16,
    id: u16,
    language: u16,
    data: &[u8],
) {
    // Standard 32-byte DWORD-aligned .res header with ordinal type/name.
    output.extend_from_slice(&(data.len() as u32).to_le_bytes());
    output.extend_from_slice(&32u32.to_le_bytes());
    for v in [u16::MAX, kind, u16::MAX, id] {
        output.extend_from_slice(&v.to_le_bytes());
    }
    output.extend_from_slice(&0u32.to_le_bytes()); // data version
    output.extend_from_slice(&0u16.to_le_bytes()); // flags
    output.extend_from_slice(&language.to_le_bytes());
    output.extend_from_slice(&0u32.to_le_bytes()); // version
    output.extend_from_slice(&0u32.to_le_bytes()); // characteristics
    output.extend_from_slice(data);
    output.resize(output.len().next_multiple_of(4), 0);
}

pub fn from_ico(input: &[u8]) -> Option<Vec<u8>> {
    if input.len() > 256 * 1024
        || input.get(..4)? != [0, 0, 1, 0]
        || u16_at(input, 4)? as usize != SIZES.len()
    {
        return None;
    }
    let mut at = 6 + 16 * SIZES.len();
    let mut res = Vec::with_capacity(input.len() + 512);
    let mut group = input.get(..6)?.to_vec();
    append_resource(&mut res, 0, 0, 0, &[]);
    for (i, size) in SIZES.into_iter().enumerate() {
        let base = 6 + 16 * i;
        let entry = input.get(base..base + 16)?;
        let length = u32_at(entry, 8)?;
        let start = u32_at(entry, 12)?;
        let end = start.checked_add(length)?;
        let png = input.get(start..end)?;
        let dim = (size % 256) as u8;
        if entry[..4] != [dim, dim, 0, 0]
            || u16_at(entry, 4)? != 1
            || u16_at(entry, 6)? != 32
            || start != at
            || png.get(..16)? != b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR"
            || png.get(16..20)? != size.to_be_bytes()
            || png.get(20..24)? != size.to_be_bytes()
            || png.get(24..26)? != [8, 6]
        {
            return None;
        }
        let id = 201 + i as u16;
        append_resource(&mut res, 3, id, 0, png); // RT_ICON
        group.extend_from_slice(&entry[..12]);
        group.extend_from_slice(&id.to_le_bytes());
        at = end;
    }
    if at != input.len() {
        return None;
    }
    append_resource(&mut res, 14, GROUP_ID, 0, &group); // RT_GROUP_ICON
    Some(res)
}

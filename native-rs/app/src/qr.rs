use qrcode::{Color, EcLevel, QrCode};
use re_teledrive_telegram::{QrState, Telegram};
use serde_json::{Value, json};

const MAX_TOKEN_BYTES: usize = 512;
const MAX_MATRIX_SIDE: usize = 105;
const QUIET_ZONE: usize = 4;

/// Transport only the locally rendered modules. The token must not appear in
/// a URL, response header, exception, logs, analytics, or remote QR service.
/// The matrix itself is sensitive too: use the local authenticated endpoint
/// and do not cache or persist it.
pub(crate) async fn login(t: &Telegram, hash: &str) -> Result<(String, Value), crate::E> {
    match t.qr_login(hash).await? {
        QrState::Waiting { url, expires_unix } => {
            let matrix = encode(url.as_bytes())?;
            Ok((
                "phone".into(),
                json!({"qrMatrix": matrix, "expiresAt": expires_unix}),
            ))
        }
        QrState::PasswordNeeded => Ok(("password".into(), json!({}))),
        QrState::Ready => Ok(("ready".into(), json!({}))),
    }
}

fn encode(data: &[u8]) -> Result<Vec<Vec<bool>>, crate::E> {
    if data.is_empty() || data.len() > MAX_TOKEN_BYTES {
        return Err("invalid Telegram QR data length".into());
    }
    let code = QrCode::with_error_correction_level(data, EcLevel::M)
        .map_err(|_| "could not generate Telegram QR code")?;
    let width = code.width();
    let side = width + 2 * QUIET_ZONE;
    if side > MAX_MATRIX_SIDE {
        return Err("Telegram QR matrix is too large".into());
    }
    let mut matrix = vec![vec![false; side]; side];
    for (y, row) in matrix[QUIET_ZONE..QUIET_ZONE + width]
        .iter_mut()
        .enumerate()
    {
        for (x, module) in row[QUIET_ZONE..QUIET_ZONE + width].iter_mut().enumerate() {
            *module = code[(x, y)] == Color::Dark;
        }
    }
    Ok(matrix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_content_yields_square_boolean_matrix_with_quiet_zone() {
        let m = encode(b"tg://login?token=synthetic-example-only").unwrap();
        let n = m.len();
        assert!((29..=MAX_MATRIX_SIDE).contains(&n));
        assert!(m.iter().all(|row| row.len() == n));
        assert!(m[QUIET_ZONE][QUIET_ZONE]);
        assert!((0..n).all(|i| {
            (0..QUIET_ZONE).all(|q| !m[i][q] && !m[q][i] && !m[n - 1 - q][i] && !m[i][n - 1 - q])
        }));
    }

    #[test]
    fn oversized_data_is_rejected_without_echoing_contents() {
        assert!(encode(&[]).is_err());
        let input = vec![b'x'; MAX_TOKEN_BYTES + 1];
        assert_eq!(
            encode(&input).unwrap_err().to_string(),
            "invalid Telegram QR data length"
        );
    }
}

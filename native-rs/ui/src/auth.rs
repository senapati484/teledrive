use crate::{
    esc,
    layout::{icon, tr},
    App,
};
use serde_json::Value;
use std::fmt::Write;

/// Telegram login tokens never travel to a third-party QR image service or into browser storage.
/// Only a bounded, real QR matrix prepared by the native host is accepted.
pub fn decode_qr(v: &Value) -> Option<Vec<Vec<bool>>> {
    let rows = v.as_array()?;
    let n = rows.len();
    if !(21..=177).contains(&n) || (n - 21) % 4 != 0 {
        return None;
    }
    rows.iter()
        .map(|row| {
            let cells = row.as_array()?;
            if cells.len() != n {
                return None;
            }
            cells.iter().map(Value::as_bool).collect()
        })
        .collect()
}
fn qr_svg(q: &[Vec<bool>]) -> String {
    let n = q.len() + 8;
    let mut path = String::new();
    for (y, row) in q.iter().enumerate() {
        let mut x = 0;
        while x < row.len() {
            if !row[x] {
                x += 1;
                continue;
            }
            let start = x;
            while x < row.len() && row[x] {
                x += 1
            }
            let w = x - start;
            let _ = write!(path, "M{} {}h{w}v1h-{w}z", start + 4, y + 4);
        }
    }
    format!("<svg class='login-qr' role='img' aria-label='Telegram sign-in QR code' viewBox='0 0 {n} {n}' shape-rendering='crispEdges'><rect width='{n}' height='{n}' fill='white'/><path d='{path}' fill='black'/></svg>")
}
pub fn page(a: &App) -> String {
    let brand=format!("<div class='auth-brand'><img width='58' height='58' src='./teledrive.png' alt=''><div><strong>TeleDrive</strong><small>{}</small></div></div>",tr(a,"auth.tagline"));
    let tabs = if a.auth == "phone" && a.can("login_qr") {
        format!("<div class='auth-tabs'><button data-act='phone_view' aria-pressed='{}'>{}</button><button data-act='login_qr' aria-pressed='{}'>{}</button></div>",a.qr.is_none(),tr(a,"auth.phone.tabPhone"),a.qr.is_some(),tr(a,"auth.phone.tabQr"))
    } else {
        String::new()
    };
    if a.auth == "phone" {
        if let Some(q) = a.qr.as_ref() {
            let time = a
                .expires
                .map(|s| {
                    format!(
                        "<small>Expires at {:02}:{:02}:{:02} UTC</small>",
                        (s / 3600) % 24,
                        (s / 60) % 60,
                        s % 60
                    )
                })
                .unwrap_or_default();
            return format!("<main class='auth'>{brand}<section class='auth-card'>{tabs}<h1>{}</h1><p>{}</p>{}{time}<button data-act='login_qr' class='primary'>Check / refresh</button>{}</section></main>",tr(a,"auth.qr.title"),tr(a,"auth.qr.scanInstruction"),qr_svg(q),crate::notice(a));
        }
    }
    let (title,desc,label,button,input)=match a.auth.as_str() {
 "phone"=>("auth.phone.title","auth.phone.subtitle","auth.phone.label","auth.phone.next","type='tel' autocomplete='tel' placeholder='+1 234 567 8900' maxlength='40'"),
 "code"=>("auth.otp.title","Enter the verification code Telegram sent you.","auth.otp.title","auth.otp.verify","type='text' inputmode='numeric' autocomplete='one-time-code' maxlength='12'"),
 "password"=>("auth.password.title","auth.password.subtitle","auth.password.label","auth.password.signIn","type='password' autocomplete='current-password' maxlength='1024'"),
 "locked"=>("Locked","Enter your TeleDrive passcode","App passcode","Unlock","type='password' autocomplete='off' maxlength='1024'"),
 _=>return format!("<main class='auth'><section class='auth-card'><img width='54' src='./teledrive.png' alt=''><h1>TeleDrive</h1><p role='status'>{}</p><button data-act='retry' aria-label='Retry'>{}</button></section></main>", if a.busy {tr(a,"auth.loading")}else{esc(a.error.as_deref().unwrap_or("Could not connect to TeleDrive desktop."))},icon("retry")),
 };
    format!("<main class='auth'>{brand}<section class='auth-card'>{tabs}<span class='auth-mark'>{}</span><h1>{}</h1><p>{}</p><form data-form='auth'><label for='credential'>{}</label><input id='credential' name='credential' {} required><button class='primary' {}>{}</button></form>{}</section></main>",icon(if a.auth=="phone"{"phone"}else{"lock"}),tr(a,title),tr(a,desc),tr(a,label),input,if a.busy{"disabled"}else{""},tr(a,button),crate::notice(a))
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn qr_accepts_only_square_boolean_symbol_sizes() {
        assert!(decode_qr(&json!(vec![vec![true; 21]; 21])).is_some());
        assert!(decode_qr(&json!(vec![vec![true; 20]; 21])).is_none());
        assert!(decode_qr(&json!(vec![vec![true; 22]; 22])).is_none());
        assert!(decode_qr(&json!(vec![vec!["<script>"; 21]; 21])).is_none());
    }
    #[test]
    fn qr_inert_and_local() {
        let h = qr_svg(&vec![vec![true; 21]; 21]);
        assert!(h.contains("0 0 29 29"));
        assert!(h.contains("M4 4h21v1h-21z"));
        assert!(!h.contains("href="));
    }
}

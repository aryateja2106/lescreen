//! Pairing helpers: token + code generation, install one-liner formatting,
//! and ASCII QR rendering for the terminal.

use base64::Engine;
use qrcode::render::svg::Color as SvgColor;
use qrcode::QrCode;
use rand::Rng;

/// Default lifetime of a pair token: 10 minutes.
pub const PAIR_TOKEN_TTL_SECONDS: i64 = 600;

/// Generate a fresh `(code, token)` pair.
///
/// `code` is the human-friendly 8-character form (`XXXX-XXXX`) you type by
/// hand if you cannot copy/paste. `token` is a base64-encoded 32-byte random
/// blob used as the bearer token on `/v1/pair/complete`.
pub fn generate_pair() -> (String, String) {
    (random_code(), random_token())
}

/// Random 8-character code formatted `XXXX-XXXX` from a Crockford-ish alphabet
/// (digits + uppercase letters minus visually-confusable I/O/0/1).
fn random_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = rand::thread_rng();
    let chars: String = (0..8)
        .map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char)
        .collect();
    format!("{}-{}", &chars[..4], &chars[4..])
}

/// Cryptographically-random 32-byte agent/pair token, base64url-encoded.
pub fn random_token() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Format the install one-liner the user copies onto the target machine.
pub fn install_oneliner(hub_url: &str, token: &str, label: Option<&str>) -> String {
    let label_arg = label
        .map(|l| format!(" --label '{}'", l.replace('\'', "'\\''")))
        .unwrap_or_default();
    format!(
        "curl -fsSL {hub}/install.sh | bash -s -- --hub {hub} --token {tok}{label}",
        hub = hub_url.trim_end_matches('/'),
        tok = token,
        label = label_arg,
    )
}

/// Render a QR code for the given payload as a scannable SVG image.
/// Returns an empty string if generation fails.
pub fn svg_qr(payload: &str) -> String {
    let Ok(code) = QrCode::new(payload.as_bytes()) else {
        return String::new();
    };
    code.render()
        .min_dimensions(320, 320)
        .quiet_zone(true)
        .dark_color(SvgColor("#000000"))
        .light_color(SvgColor("#ffffff"))
        .build()
}

/// Render a QR code for the given payload as block-character ASCII suitable
/// for a dark terminal. Returns an empty string if QR generation fails — QR
/// is a convenience, never load-bearing.
pub fn ascii_qr(payload: &str) -> String {
    let Ok(code) = QrCode::new(payload.as_bytes()) else {
        return String::new();
    };
    let modules: Vec<Vec<bool>> = code
        .to_colors()
        .chunks(code.width())
        .map(|row| row.iter().map(|c| *c == qrcode::Color::Dark).collect())
        .collect();
    let width = code.width();
    let mut out = String::new();
    let mut y = 0;
    while y < modules.len() {
        for x in 0..width {
            let top = modules[y][x];
            let bottom = if y + 1 < modules.len() {
                modules[y + 1][x]
            } else {
                false
            };
            let glyph = match (top, bottom) {
                (true, true) => '\u{2588}',   // full block
                (true, false) => '\u{2580}',  // upper half
                (false, true) => '\u{2584}',  // lower half
                (false, false) => ' ',
            };
            out.push(glyph);
        }
        out.push('\n');
        y += 2;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_format() {
        let (code, token) = generate_pair();
        assert_eq!(code.len(), 9);
        assert_eq!(&code[4..5], "-");
        assert!(token.len() >= 40);
    }

    #[test]
    fn oneliner_quotes_label() {
        let s = install_oneliner("https://hub.example/", "TOK", Some("DataFlow VM"));
        assert!(s.contains("--hub https://hub.example"));
        assert!(s.contains("--token TOK"));
        assert!(s.contains("--label 'DataFlow VM'"));
    }

    #[test]
    fn qr_renders_non_empty() {
        let qr = ascii_qr("hello-world");
        assert!(!qr.is_empty());
    }
}

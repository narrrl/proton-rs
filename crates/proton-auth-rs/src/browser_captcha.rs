//! Proton's CAPTCHA in the user's own browser, for a desktop app without a web
//! view (feature `browser-captcha`).
//!
//! The page Proton shows reports to the page around it. Here that is a local
//! file, which puts the token into a text field to copy into the app. Only the
//! token crosses over: no password and no session goes near the browser.

use std::io::{self, Write as _};
use std::process::Command;

/// The local page, deleted on drop. Keep it until the sign-in went on.
pub struct Page(#[allow(dead_code, reason = "held for its drop")] tempfile::TempPath);

/// Open the page for `url`, the `verification_url` of the challenge. `app` is
/// the app's name as the user knows it.
///
/// Fails when `url` is not Proton's verification page or no browser starts.
pub fn open(app: &str, url: &str) -> io::Result<Page> {
    let html = page(app, url)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a verification page"))?;
    let mut file = tempfile::Builder::new()
        .prefix("proton-verification-")
        .suffix(".html")
        .tempfile()?;
    file.write_all(html.as_bytes())?;
    let path = file.into_temp_path();
    let opener = if cfg!(target_os = "windows") {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = Command::new(opener).arg(&path).spawn()?;
    // Collect it when it ends, or it stays as a zombie.
    std::thread::spawn(move || child.wait());
    Ok(Page(path))
}

fn page(app: &str, url: &str) -> Option<String> {
    if !url.starts_with("https://verify.proton.me/?") || url.len() > 16_384 {
        return None;
    }
    let source = serde_json::to_string(url).ok()?.replace('<', "\\u003c");
    let app = app.replace('&', "&amp;").replace('<', "&lt;");
    Some(format!(
        r#"<!doctype html><meta charset="utf-8">
<title>{app} verification</title>
<style>body{{font:18px system-ui;max-width:800px;margin:24px auto;padding:16px}}iframe{{width:100%;height:520px;border:0}}textarea{{width:100%;height:100px}}</style>
<h1>Verify your sign-in</h1><p>Complete Proton’s CAPTCHA. Then copy the token below and paste it into {app}.</p>
<iframe title="Proton verification" referrerpolicy="no-referrer"></iframe>
<label>Verification token<textarea readonly placeholder="The token appears here after verification"></textarea></label>
<script>
const frame=document.querySelector('iframe');frame.src={source};
window.addEventListener('message', event=>{{
 if(event.origin!=='https://verify.proton.me'||event.source!==frame.contentWindow)return;
 try{{const data=typeof event.data==='string'?JSON.parse(event.data):event.data;
 if(data.type==='HUMAN_VERIFICATION_SUCCESS'&&data.payload.type==='captcha'&&
 typeof data.payload.token==='string'&&data.payload.token.length<=8192){{
 const output=document.querySelector('textarea');output.value=data.payload.token;output.focus();output.select();
 }} }}catch{{}}
}});
</script>"#
    ))
}

#[cfg(test)]
mod tests {
    use super::page;

    #[test]
    fn only_protons_page_is_shown_and_nothing_breaks_out_of_the_script() {
        for url in [
            "http://verify.proton.me/?token=x",
            "https://verify.proton.me.evil/?token=x",
            "https://verify.proton.me@evil/?token=x",
        ] {
            assert!(page("App", url).is_none());
        }
        let html = page("A <b>", "https://verify.proton.me/?token=</script>").unwrap();
        assert!(!html.contains("token=</script>"));
        assert!(html.contains("event.source!==frame.contentWindow"));
        assert!(html.contains("A &lt;b>"));
    }
}

//! The HTML page a browser sees at the relay's address, rendered once from
//! its NIP-11 information document, and the images it shows.

use serde_json::Value;

pub const FAVICON: &[u8] = include_bytes!("../assets/favicon.ico");
pub const ICON: &[u8] = include_bytes!("../assets/icon.png");
pub const BANNER: &[u8] = include_bytes!("../assets/banner.jpg");
pub(crate) const FONTS: &[(&str, &[u8])] = &[
    (
        "/fonts/poppins-bold.woff2",
        include_bytes!("../assets/fonts/poppins-bold.woff2"),
    ),
    (
        "/fonts/poppins-extrabold.woff2",
        include_bytes!("../assets/fonts/poppins-extrabold.woff2"),
    ),
    (
        "/fonts/inter-display-medium.woff2",
        include_bytes!("../assets/fonts/inter-display-medium.woff2"),
    ),
    (
        "/fonts/inter-display-semibold.woff2",
        include_bytes!("../assets/fonts/inter-display-semibold.woff2"),
    ),
    (
        "/fonts/vazirmatn-arabic.woff2",
        include_bytes!("../assets/fonts/vazirmatn-arabic.woff2"),
    ),
];
pub(crate) const NAME: &str = "nostr.buzz Relay";

/// The URL of an asset served at `path` on the host at `public_url`.
pub fn asset_url(public_url: &str, path: &str) -> String {
    let after_scheme = public_url.find("://").map_or(0, |i| i + 3);
    let origin = match public_url[after_scheme..].find(['/', '?', '#']) {
        Some(end) => &public_url[..after_scheme + end],
        None => public_url,
    };
    format!("{origin}{path}")
}

/// Escape text for HTML, inside an element or a quoted attribute.
fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            c => out.push(c),
        }
    }
    out
}

/// `url`, escaped for an attribute, if it has one of `schemes`, so a
/// misconfigured URL can't be `javascript:` or `data:`.
fn safe_url(url: &str, schemes: &[&str]) -> Option<String> {
    let lower = url.trim().to_ascii_lowercase();
    let ok = schemes.iter().any(|scheme| lower.starts_with(scheme))
        && !url.trim().chars().any(char::is_whitespace);
    ok.then(|| esc(url.trim()))
}

const HTTP: &[&str] = &["http://", "https://"];

/// Whether `text` is shaped like `user@host.tld`. No `:` or `/`, so
/// `javascript:alert(1)//@x.com` doesn't pass.
fn is_email(text: &str) -> bool {
    let plain =
        |s: &str| !s.is_empty() && !s.contains(|c: char| c.is_whitespace() || "@:/".contains(c));
    match text.split_once('@') {
        Some((user, host)) => {
            plain(user)
                && plain(host)
                && host
                    .split_once('.')
                    .is_some_and(|(a, b)| !a.is_empty() && plain(b))
        }
        None => false,
    }
}

/// The operator's contact, linked when it's an email address or a web page.
fn contact_html(contact: &str) -> String {
    if let Some(addr) = contact.strip_prefix("mailto:") {
        if is_email(addr) {
            return format!(r#"<a href="mailto:{0}">{0}</a>"#, esc(addr));
        }
    } else if let Some(url) = safe_url(contact, HTTP) {
        return format!(r#"<a href="{url}" target="_blank" rel="noopener">{url}</a>"#);
    } else if is_email(contact) {
        return format!(r#"<a href="mailto:{0}">{0}</a>"#, esc(contact));
    }
    esc(contact)
}

/// The landing page for the relay at `relay_url`, described by `info`.
pub fn render(info: &Value, relay_url: &str) -> String {
    render_with_membership(info, relay_url, false)
}

pub(crate) fn render_with_membership(info: &Value, relay_url: &str, managed: bool) -> String {
    let field = |key: &str| info[key].as_str().filter(|v| !v.is_empty());
    let name = esc(field("name").unwrap_or(NAME));
    let description = field("description").map(esc);
    let icon = field("icon").and_then(|url| safe_url(url, HTTP));
    let banner = field("banner").and_then(|url| safe_url(url, HTTP));
    let contact = field("contact").map(contact_html);
    let version = field("version").map(esc);
    let relay = esc(relay_url);
    let membership = if managed {
        r#"<section class="membership-entry" aria-label="Relay membership">
          <p>Request membership to publish on this relay. An administrator reviews each request.</p>
          <div class="membership-actions">
            <a class="membership-link" href="/membership">Request membership</a>
            <a class="admin-entry-link" href="/admin">Admin sign in</a>
          </div>
        </section>"#
    } else {
        ""
    };

    let mut head = String::new();
    if let Some(description) = &description {
        head += &format!(
            r#"
  <meta name="description" content="{description}">
  <meta property="og:description" content="{description}">
  <meta name="twitter:description" content="{description}">"#
        );
    }
    if let Some(icon) = &icon {
        head += &format!(
            r#"
  <link rel="apple-touch-icon" href="{icon}">"#
        );
    }
    if let Some(image) = banner.as_ref().or(icon.as_ref()) {
        head += &format!(
            r#"
  <meta property="og:image" content="{image}">
  <meta name="twitter:image" content="{image}">"#
        );
    }
    let card = if banner.is_some() {
        "summary_large_image"
    } else {
        "summary"
    };

    let banner = banner
        .map(|url| format!(r#"<img class="banner" src="{url}" alt="">"#))
        .unwrap_or_default();
    let icon = icon
        .map(|url| format!(r#"<div class="icon"><img src="{url}" alt=""></div>"#))
        .unwrap_or_default();
    let description = description
        .map(|d| format!(r#"<p class="description" dir="auto">{d}</p>"#))
        .unwrap_or_default();
    let contact = contact
        .map(|c| format!(r#"<p class="contact" dir="auto">{c}</p>"#))
        .unwrap_or_default();
    let version = version
        .map(|v| format!(r#" <span class="version">v{v}</span>"#))
        .unwrap_or_default();

    format!(
        r##"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{name}</title>
  <link rel="icon" href="/favicon.ico">
  <meta name="theme-color" content="#f7f4ee" media="(prefers-color-scheme: light)">
  <meta name="theme-color" content="#131313" media="(prefers-color-scheme: dark)">
  <meta property="og:type" content="website">
  <meta property="og:title" content="{name}">
  <meta name="twitter:card" content="{card}">
  <meta name="twitter:title" content="{name}">{head}
  <style>{STYLE}</style>
</head>
<body>
  <main class="card">
    {banner}
    <div class="card-body">
      {icon}
      <h1 dir="auto">{name}</h1>
      {description}
      {contact}
      <div class="relay-url">
        <input class="relay-url-input" type="text" value="{relay}" aria-label="Relay URL" dir="ltr" readonly>
        <button class="copy-btn" type="button" onclick="copyUrl(this)" aria-label="Copy relay URL">
          <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>
          <span class="label">Copy</span>
        </button>
      </div>
      {membership}
    </div>
  </main>
  <footer><a href="{REPOSITORY}" target="_blank" rel="noopener">{NAME}</a>{version}</footer>
  <script>{SCRIPT}</script>
</body>
</html>
"##
    )
}

pub const REPOSITORY: &str = "https://github.com/nostr-buzz/relay";

const STYLE: &str = include_str!("../assets/landing.css");

const SCRIPT: &str = r#"
    function copyUrl(btn){
      var input=btn.parentNode.querySelector('.relay-url-input');
      navigator.clipboard.writeText(input.value).then(function(){
        var label=btn.querySelector('.label');
        label.textContent='Copied!';
        setTimeout(function(){label.textContent='Copy';},1500);
      });
    }
  "#;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn links_assets_at_the_origin() {
        assert_eq!(
            asset_url("https://relay.example", "/icon.png"),
            "https://relay.example/icon.png"
        );
        assert_eq!(
            asset_url("https://relay.example/", "/icon.png"),
            "https://relay.example/icon.png"
        );
        assert_eq!(
            asset_url("http://h:8080/a/b?c", "/icon.png"),
            "http://h:8080/icon.png"
        );
    }

    #[test]
    fn escapes_what_it_shows() {
        let html = render(
            &json!({"name": "<script>alert(1)</script>", "description": "\"quoted\" & more"}),
            "wss://relay.example/\"><script>",
        );
        assert!(!html.contains("<script>alert"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("&quot;quoted&quot; &amp; more"));
        assert!(html.contains(r#"value="wss://relay.example/&quot;&gt;&lt;script&gt;""#));
    }

    #[test]
    fn links_only_safe_urls() {
        let html = render(
            &json!({"icon": "javascript:alert(1)", "banner": "https://x.example/b.jpg"}),
            "wss://x.example",
        );
        assert!(!html.contains("javascript:"));
        assert!(html.contains(r#"src="https://x.example/b.jpg""#));
        assert!(html.contains("summary_large_image"));
    }

    #[test]
    fn shows_the_version() {
        let html = render(&json!({"version": "2.0.0"}), "wss://x.example");
        assert!(html.contains(r#"<span class="version">v2.0.0</span>"#));
        assert!(!render(&json!({}), "wss://x.example").contains(r#"class="version""#));
    }

    #[test]
    fn links_contacts() {
        assert_eq!(
            contact_html("a@b.co"),
            r#"<a href="mailto:a@b.co">a@b.co</a>"#
        );
        assert_eq!(
            contact_html("mailto:a@b.co"),
            r#"<a href="mailto:a@b.co">a@b.co</a>"#
        );
        assert!(contact_html("https://b.co/me").starts_with(r#"<a href="https://b.co/me""#));
        assert_eq!(
            contact_html("javascript:alert(1)//@x.com"),
            "javascript:alert(1)//@x.com"
        );
        assert_eq!(contact_html("npub1 <b>"), "npub1 &lt;b&gt;");
    }
}

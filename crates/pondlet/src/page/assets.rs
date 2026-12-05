//! The page's files, compiled into the binary from `crates/pondlet/web/`:
//! plain HTML, CSS and JavaScript modules - no framework, no build step,
//! nothing fetched from anywhere else. Each is served with a strong `ETag`
//! (a hash of its bytes, taken once) and `Cache-Control: no-cache`, so a
//! reload costs one conditional request per file and a 304 for each that is
//! unchanged.
//!
//! Only the sign-in page, its script, the module it imports (`proto.js`),
//! the stylesheet and the icon are `public` (served without a session);
//! everything else needs one.

use std::sync::OnceLock;

pub struct Asset {
    pub path: &'static str,
    pub content_type: &'static str,
    pub bytes: &'static [u8],
    /// Served without a session (the sign-in page needs it).
    pub public: bool,
    etag: OnceLock<String>,
}

impl Asset {
    const fn new(
        path: &'static str,
        content_type: &'static str,
        bytes: &'static [u8],
        public: bool,
    ) -> Self {
        Self {
            path,
            content_type,
            bytes,
            public,
            etag: OnceLock::new(),
        }
    }

    /// `"<16 hex>"`: FNV-1a of the bytes and their length. Strong: it names
    /// these exact bytes.
    pub fn etag(&self) -> &str {
        self.etag.get_or_init(|| {
            format!(
                "\"{:016x}-{:x}\"",
                crate::util::fnv1a(self.bytes),
                self.bytes.len()
            )
        })
    }
}

const HTML: &str = "text/html; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const SVG: &str = "image/svg+xml";

static INDEX: Asset = Asset::new("/", HTML, include_bytes!("../../web/index.html"), false);
static SIGN_IN: Asset = Asset::new("/", HTML, include_bytes!("../../web/signin.html"), true);

/// Every file but the two pages at `/`.
pub static FILES: [Asset; 14] = [
    Asset::new(
        "/style.css",
        CSS,
        include_bytes!("../../web/style.css"),
        true,
    ),
    Asset::new(
        "/favicon.svg",
        SVG,
        include_bytes!("../../web/favicon.svg"),
        true,
    ),
    Asset::new(
        "/signin.js",
        JS,
        include_bytes!("../../web/signin.js"),
        true,
    ),
    Asset::new("/app.js", JS, include_bytes!("../../web/app.js"), false),
    Asset::new("/dom.js", JS, include_bytes!("../../web/dom.js"), false),
    // *(review)* Public: the sign-in page trades its key with it. Code, no data.
    Asset::new("/proto.js", JS, include_bytes!("../../web/proto.js"), true),
    Asset::new(
        "/layout.js",
        JS,
        include_bytes!("../../web/layout.js"),
        false,
    ),
    Asset::new("/term.js", JS, include_bytes!("../../web/term.js"), false),
    Asset::new("/keys.js", JS, include_bytes!("../../web/keys.js"), false),
    Asset::new("/model.js", JS, include_bytes!("../../web/model.js"), false),
    Asset::new("/words.js", JS, include_bytes!("../../web/words.js"), false),
    Asset::new(
        "/panels.js",
        JS,
        include_bytes!("../../web/panels.js"),
        false,
    ),
    Asset::new(
        "/dialogs.js",
        JS,
        include_bytes!("../../web/dialogs.js"),
        false,
    ),
    Asset::new(
        "/modpanel.js",
        JS,
        include_bytes!("../../web/modpanel.js"),
        false,
    ),
];

/// The page, for a signed-in browser.
pub fn index() -> &'static Asset {
    &INDEX
}

/// The sign-in page, for anyone else.
pub fn sign_in_page() -> &'static Asset {
    &SIGN_IN
}

pub fn find(path: &str) -> Option<&'static Asset> {
    FILES.iter().find(|asset| asset.path == path)
}

/// Every byte a first load fetches: the page and every file.
pub fn total_bytes() -> usize {
    INDEX.bytes.len() + FILES.iter().map(|asset| asset.bytes.len()).sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn under_the_budget_and_no_inline_script_or_style() {
        // Design 6.6: every asset under 200 KB in total.
        assert!(total_bytes() < 200 * 1024, "{} bytes", total_bytes());
        for page in [&INDEX, &SIGN_IN] {
            let text = std::str::from_utf8(page.bytes).unwrap();
            // Scripts only by `src`, styles only by `<link>`: the CSP allows
            // nothing inline, so nothing inline may be needed.
            assert!(!text.contains("<style"), "{}", page.path);
            assert!(!text.contains(" style="), "{}", page.path);
            for (index, _) in text.match_indices("<script") {
                let tag = &text[index..text[index..].find('>').unwrap() + index];
                assert!(
                    tag.contains("src="),
                    "inline script in {}: {tag}",
                    page.path
                );
            }
            assert!(!text.contains("http://") && !text.contains("https://"));
        }
        for asset in &FILES {
            let text = std::str::from_utf8(asset.bytes).unwrap();
            // Nothing from another origin.
            assert!(
                !text.contains("http://") && !text.contains("https://")
                    || asset.path == "/favicon.svg",
                "{} names another origin",
                asset.path
            );
            assert!(!text.contains("innerHTML"), "{} uses innerHTML", asset.path);
            assert!(!text.contains("eval("), "{} uses eval", asset.path);
        }
    }

    #[test]
    fn etags_name_the_bytes() {
        let first = find("/app.js").unwrap();
        assert_eq!(first.etag(), first.etag());
        assert_ne!(
            find("/app.js").unwrap().etag(),
            find("/dom.js").unwrap().etag()
        );
        assert!(first.etag().starts_with('"') && first.etag().ends_with('"'));
    }

    /// *(review)* The sign-in page's imports are served to it, without a
    /// session.
    #[test]
    fn the_sign_in_page_imports_only_public_files() {
        let text = std::str::from_utf8(find("/signin.js").unwrap().bytes).unwrap();
        for line in text.lines().filter(|line| line.starts_with("import ")) {
            let start = line.find("'./").unwrap() + 2;
            let name = &line[start..start + line[start..].find('\'').unwrap()];
            assert!(find(name).is_some_and(|asset| asset.public), "{name}");
        }
    }

    #[test]
    fn every_module_the_page_imports_is_served() {
        for asset in FILES.iter().chain([&INDEX, &SIGN_IN]) {
            let text = std::str::from_utf8(asset.bytes).unwrap();
            for line in text.lines() {
                let line = line.trim();
                let Some(rest) = line
                    .strip_prefix("import ")
                    .or_else(|| line.strip_prefix("} from "))
                else {
                    continue;
                };
                if let Some(start) = rest.find("'./") {
                    let name = &rest[start + 2..];
                    let name = &name[..name.find('\'').unwrap()];
                    assert!(find(name).is_some(), "{} imports {name}", asset.path);
                }
            }
        }
    }
}

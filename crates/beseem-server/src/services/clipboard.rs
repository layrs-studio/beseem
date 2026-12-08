//! The app password the user just copied on their provider's page, picked up from the
//! clipboard so there is nothing to paste. Read here, in the app's own process: the
//! password never goes through the web page. Only a value shaped like an app password
//! counts, never what was already copied when the user opened the dialog, and a value
//! the server refused is never tried again (failed sign-ins can lock an account).

use sha2::Digest;
use std::collections::HashSet;
use std::sync::Mutex;
use zeroize::Zeroizing;

type Reader = Box<dyn Fn() -> Option<String> + Send + Sync>;

#[derive(Default)]
pub struct ClipboardWatch {
    /// What the clipboard held when the watch started (its fingerprint).
    baseline: Mutex<Option<String>>,
    /// Values already tried (fingerprints).
    tried: Mutex<HashSet<String>>,
    /// Replaces the system clipboard (tests).
    fake: Mutex<Option<Reader>>,
}

fn print(text: &str) -> String {
    format!("{:x}", sha2::Sha256::digest(text.as_bytes()))
}

/// An app password as providers show it: 16 letters or digits, by groups of four with
/// spaces or dashes ("abcd efgh ijkl mnop", "abcd-efgh-ijkl-mnop"), or 16 lowercase
/// letters in one piece.
pub fn looks_like_app_password(text: &str) -> bool {
    let text = text.trim();
    let groups: Vec<&str> = text.split([' ', '-']).collect();
    let grouped = groups.len() == 4 && groups.iter().all(|g| g.len() == 4 && g.chars().all(|c| c.is_ascii_alphanumeric()));
    let single = text.len() == 16 && text.chars().all(|c| c.is_ascii_lowercase());
    grouped || single
}

fn system_text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

fn system_clear(expected: &str) {
    if let Ok(mut clipboard) = arboard::Clipboard::new() {
        if clipboard.get_text().ok().as_deref() == Some(expected) {
            let _ = clipboard.clear();
        }
    }
}

impl ClipboardWatch {
    pub fn fake(&self, reader: impl Fn() -> Option<String> + Send + Sync + 'static) {
        *self.fake.lock().unwrap_or_else(|p| p.into_inner()) = Some(Box::new(reader));
    }

    async fn text(&self) -> Option<Zeroizing<String>> {
        if let Some(reader) = self.fake.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            return reader().map(Zeroizing::new);
        }
        tokio::task::spawn_blocking(system_text).await.ok().flatten().map(Zeroizing::new)
    }

    /// Starts watching: what the clipboard holds now is ignored.
    pub async fn start(&self) {
        let now = self.text().await.map(|t| print(t.trim()));
        *self.baseline.lock().unwrap_or_else(|p| p.into_inner()) = now;
        self.tried.lock().unwrap_or_else(|p| p.into_inner()).clear();
    }

    /// A newly copied app password, not tried before. `take` marks it tried.
    pub async fn new_password(&self) -> Option<Zeroizing<String>> {
        let text = self.text().await?;
        let text = Zeroizing::new(text.trim().to_string());
        if !looks_like_app_password(&text) {
            return None;
        }
        let fingerprint = print(&text);
        if self.baseline.lock().unwrap_or_else(|p| p.into_inner()).as_deref() == Some(fingerprint.as_str()) {
            return None;
        }
        if !self.tried.lock().unwrap_or_else(|p| p.into_inner()).insert(fingerprint) {
            return None;
        }
        Some(text)
    }

    /// Empties the clipboard once the password is in the vault (if it still holds it).
    pub async fn clear(&self, used: &str) {
        if self.fake.lock().unwrap_or_else(|p| p.into_inner()).is_some() {
            return;
        }
        let used = used.to_string();
        let _ = tokio::task::spawn_blocking(move || system_clear(&used)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn app_password_shapes() {
        for yes in ["abcd efgh ijkl mnop", " abcd-efgh-ijkl-mnop\n", "abcdefghijklmnop", "ab1d EFGH ijkl mnop"] {
            assert!(looks_like_app_password(yes), "{yes}");
        }
        for no in ["", "hello world", "abcdefghijklmno", "ABCDEFGHIJKLMNOP", "abcd efgh ijkl", "abcd efgh ijkl mnop qrst", "abcd_efgh_ijkl_mnop", "https://example.com/abcdefgh"] {
            assert!(!looks_like_app_password(no), "{no}");
        }
    }

    #[tokio::test]
    async fn only_a_new_password_and_only_once() {
        let clip = Arc::new(Mutex::new(String::from("abcd efgh ijkl mnop")));
        let watch = ClipboardWatch::default();
        let read = clip.clone();
        watch.fake(move || Some(read.lock().unwrap().clone()));
        watch.start().await;
        assert!(watch.new_password().await.is_none(), "already there when the dialog opened");
        *clip.lock().unwrap() = "some text".into();
        assert!(watch.new_password().await.is_none());
        *clip.lock().unwrap() = "wxyz wxyz wxyz wxyz".into();
        assert_eq!(watch.new_password().await.as_deref().map(String::as_str), Some("wxyz wxyz wxyz wxyz"));
        assert!(watch.new_password().await.is_none(), "never tried twice");
    }
}

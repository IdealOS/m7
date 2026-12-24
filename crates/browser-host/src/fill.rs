//! Filling saved passwords into sign-in forms: the page's origin as the vault
//! knows it, and the scripts that find a sign-in form and fill it.
//!
//! The scripts run in the page's own world (Servo has no isolated worlds), so the
//! page can see them. That's why they run only when the person picks a login, and
//! only on the top-level page of the origin the login is for: the page is given
//! nothing it wouldn't get once the person typed it in.

use url::Url;

/// The origin the vault knows a page by (`https://bsky.app`, with a port only if
/// it isn't the scheme's own), or none for a page that isn't http or https.
pub fn origin_of(url: &Url) -> Option<String> {
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let origin = url.origin();
    origin.is_tuple().then(|| origin.ascii_serialization())
}

/// Finding the fields, shared by both scripts: visible, editable inputs; the
/// password field (one not for a new password, if there's a choice); and the
/// username field: one marked `autocomplete="username"`, else the last text field
/// before the password in its form, else, with no password field (the first step
/// of a two-step sign-in), one that looks like a username or email.
const FIND: &str = r#"
const shown = (e) => !e.disabled && !e.readOnly && e.getClientRects().length > 0;
const auto = (e) => (e.getAttribute("autocomplete") || "").toLowerCase();
const inputs = Array.from(document.querySelectorAll("input")).filter(shown);
const passwords = inputs.filter((e) => e.type === "password");
const password = passwords.find((e) => !auto(e).includes("new-password")) || passwords[0] || null;
const texty = (e) => ["text", "email", "tel", ""].includes(e.type);
let user = inputs.find((e) => texty(e) && /\b(username|email)\b/.test(auto(e))) || null;
if (!user && password) {
  const scope = password.form ? inputs.filter((e) => e.form === password.form) : inputs;
  const before = scope.filter((e) => texty(e) && (e.compareDocumentPosition(password) & Node.DOCUMENT_POSITION_FOLLOWING));
  user = before[before.length - 1] || null;
}
if (!user && !password) {
  user = inputs.find((e) => texty(e) && (e.type === "email" || /user|email|login|account/i.test(e.name + " " + e.id))) || null;
}
"#;

/// A script whose value is whether the page has a field to fill.
pub fn detect_script() -> String {
    format!("(() => {{ {FIND} return !!(user || password); }})()")
}

/// A script that fills `username` and `password` and is the number of fields it
/// filled. Values go in through the input's own `value` setter, with `input` and
/// `change` events after, so frameworks that keep their own state (React) notice.
pub fn fill_script(username: &str, password: &str) -> String {
    // JSON strings are JavaScript string literals, quotes and all.
    let u = serde_json::to_string(username).expect("a string serializes");
    let p = serde_json::to_string(password).expect("a string serializes");
    format!(
        r#"((username, secret) => {{ {FIND}
const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
const put = (e, v) => {{
  e.focus();
  setter.call(e, v);
  e.dispatchEvent(new Event("input", {{ bubbles: true }}));
  e.dispatchEvent(new Event("change", {{ bubbles: true }}));
}};
let n = 0;
if (user && username) {{ put(user, username); n++; }}
if (password) {{ put(password, secret); n++; }}
return n;
}})({u}, {p})"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_known_by_its_origin() {
        let o = |s: &str| origin_of(&Url::parse(s).unwrap());
        assert_eq!(o("https://bsky.app/login?next=/").as_deref(), Some("https://bsky.app"));
        assert_eq!(o("https://BSKY.app:443/").as_deref(), Some("https://bsky.app"));
        assert_eq!(o("http://localhost:8080/a").as_deref(), Some("http://localhost:8080"));
        assert_eq!(o("about:blank"), None);
        assert_eq!(o("data:text/html,hi"), None);
        assert_eq!(o("file:///etc/passwd"), None);
    }

    #[test]
    fn values_go_in_as_string_literals() {
        let s = fill_script("josh\"); alert(1); (\"", "pa\\ss\n</script>");
        assert!(s.ends_with(r#"})("josh\"); alert(1); (\"", "pa\\ss\n</script>")"#), "{s}");
    }
}

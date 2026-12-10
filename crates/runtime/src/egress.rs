#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EgressEntry(String);

impl EgressEntry {
    pub fn parse(text: &str) -> Option<Self> {
        if !crate::authority_entry_is_valid(text) {
            return None;
        }
        let (host, port) = match text.rsplit_once(':') {
            Some((host, "*")) => (host, "*".to_owned()),
            Some((host, port)) => (host, port.parse::<u16>().ok()?.to_string()),
            None => (text, "443".to_owned()),
        };
        let host = host.to_ascii_lowercase();
        let valid = !host.is_empty()
            && host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'));
        valid.then(|| Self(format!("{host}:{port}")))
    }

    /// Canonical authority spelling, including its port.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn admits(&self, host: &str, port: u16) -> bool {
        crate::authority_admits(&self.0, &format!("{}:{port}", host.to_ascii_lowercase()))
    }
}

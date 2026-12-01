//! URL-encoded key/value lists, like JavaScript's URLSearchParams.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Form(pub Vec<(String, String)>);

impl Form {
    pub fn parse(input: &[u8]) -> Self {
        Form(form_urlencoded::parse(input).map(|(k, v)| (k.into_owned(), v.into_owned())).collect())
    }
    pub fn from_pairs(pairs: &[(&str, &str)]) -> Self {
        Form(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
    }
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
    pub fn get_all(&self, key: &str) -> Vec<&str> {
        self.0.iter().filter(|(k, _)| k == key).map(|(_, v)| v.as_str()).collect()
    }
    pub fn has(&self, key: &str) -> bool {
        self.0.iter().any(|(k, _)| k == key)
    }
    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        if let Some(at) = self.0.iter().position(|(k, _)| k == key) {
            self.0[at].1 = value;
            let mut seen = false;
            self.0.retain(|(k, _)| {
                if k != key {
                    return true;
                }
                let keep = !seen;
                seen = true;
                keep
            });
        } else {
            self.0.push((key.to_string(), value));
        }
    }
    pub fn append(&mut self, key: &str, value: impl Into<String>) {
        self.0.push((key.to_string(), value.into()));
    }
    /// application/x-www-form-urlencoded, as URLSearchParams#toString writes it.
    pub fn encode(&self) -> String {
        form_urlencoded::Serializer::new(String::new()).extend_pairs(self.0.iter().map(|(k, v)| (k.as_str(), v.as_str()))).finish()
    }
}

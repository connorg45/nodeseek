//! A fixture with a deliberate mix of good and bad practice, used by the corpus
//! tests and by the examples in the README.

use std::collections::HashMap;

pub struct Service {
    cache: HashMap<String, String>,
}

impl Service {
    pub fn new() -> Self {
        Service {
            cache: HashMap::new(),
        }
    }

    /// Three `.unwrap()` calls live in this file, on purpose.
    pub fn load(&mut self, key: &str) -> String {
        let raw = fetch(key).unwrap();
        let parsed = parse(&raw).unwrap();
        self.cache.insert(key.to_string(), parsed.clone());
        parsed
    }

    pub fn reload(&mut self, key: &str) -> String {
        self.cache.remove(key);
        // Formatting deliberately differs from the call above: the matcher sees
        // the same structure regardless.
        let raw = fetch(
            // even with a comment wedged in
            key,
        )
        .unwrap();
        raw
    }

    pub fn get(&self, key: &str) -> Option<&String> {
        self.cache.get(key)
    }
}

impl Default for Service {
    fn default() -> Self {
        Service::new()
    }
}

fn fetch(key: &str) -> Result<String, String> {
    if key.is_empty() {
        return Err("empty key".to_string());
    }
    Ok(format!("value-for-{key}"))
}

fn parse(raw: &str) -> Result<String, String> {
    Ok(raw.trim().to_string())
}

pub fn retry(attempts: u32) {
    for _ in 0..attempts {
        log("retrying");
        log("still retrying");
    }
}

fn log(message: &str) {
    println!("{message}");
}

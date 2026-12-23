use keyring::Entry;

const SERVICE_NAME: &str = "io.github.ai-quota-widget";

fn is_valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Stores a secret exclusively inside the OS-native credential vault
/// (Windows Credential Manager, Linux Secret Service, or macOS Keychain).
/// Never writes secrets to plaintext files, environment variables, or logs.
pub fn store_secret(key: &str, value: &str) -> Result<(), String> {
    if !is_valid_key(key) {
        return Err("invalid secret key format".to_string());
    }
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return delete_secret(key);
    }
    let entry = Entry::new(SERVICE_NAME, key)
        .map_err(|e| format!("failed to initialize OS keyring entry: {}", e))?;
    entry
        .set_password(trimmed)
        .map_err(|e| format!("failed to store credential in OS keyring: {}", e))
}

/// Returns only a boolean presence flag so raw credentials never cross IPC into WebViews.
pub fn has_secret(key: &str) -> Result<bool, String> {
    if !is_valid_key(key) {
        return Err("invalid secret key format".to_string());
    }
    let entry = Entry::new(SERVICE_NAME, key)
        .map_err(|e| format!("failed to initialize OS keyring entry: {}", e))?;
    match entry.get_password() {
        Ok(val) => Ok(!val.trim().is_empty()),
        Err(_) => Ok(false),
    }
}

#[allow(dead_code)]
pub fn read_secret(key: &str) -> Result<Option<String>, String> {
    if !is_valid_key(key) {
        return Err("invalid secret key format".to_string());
    }
    let entry = Entry::new(SERVICE_NAME, key)
        .map_err(|e| format!("failed to initialize OS keyring entry: {}", e))?;
    match entry.get_password() {
        Ok(val) if !val.trim().is_empty() => Ok(Some(val)),
        Ok(_) => Ok(None),
        Err(_) => Ok(None),
    }
}

pub fn delete_secret(key: &str) -> Result<(), String> {
    if !is_valid_key(key) {
        return Err("invalid secret key format".to_string());
    }
    let entry = Entry::new(SERVICE_NAME, key)
        .map_err(|e| format!("failed to initialize OS keyring entry: {}", e))?;
    match entry.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("failed to delete credential from OS keyring: {}", e)),
    }
}

#[cfg(test)]
mod tests {
    use super::is_valid_key;

    #[test]
    fn validates_key_names_strictly() {
        assert!(is_valid_key("antigravity_token"));
        assert!(is_valid_key("PROVIDER-KEY-01"));
        assert!(!is_valid_key(""));
        assert!(!is_valid_key("bad/key"));
        assert!(!is_valid_key("bad key"));
        assert!(!is_valid_key(&"a".repeat(65)));
    }
}

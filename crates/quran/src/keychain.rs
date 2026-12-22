use std::fmt;

use anyhow::Result;

#[derive(Clone, PartialEq, Eq)]
pub struct Keys {
    client_id: String,
    secret: String,
}

impl Keys {
    pub fn new(client_id: &str, secret: &str) -> Option<Self> {
        let plain = |key: &str| {
            let key = key.trim();
            let fits = !key.is_empty()
                && !key.starts_with('-')
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.~+/=".contains(&byte));
            fits.then(|| key.to_owned())
        };
        Some(Self {
            client_id: plain(client_id)?,
            secret: plain(secret)?,
        })
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn secret(&self) -> &str {
        &self.secret
    }
}

impl fmt::Debug for Keys {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Keys(hidden)")
    }
}

pub trait KeyStore: Send + Sync {
    fn read(&self) -> Result<Option<Keys>>;
    fn write(&self, keys: &Keys) -> Result<()>;
}

pub struct Keychain {
    service: String,
}

impl Default for Keychain {
    fn default() -> Self {
        Self {
            service: "polar-chat-quran-foundation".into(),
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use anyhow::{Context, ensure};
    use objc2_core_foundation::{
        CFArray, CFBoolean, CFDate, CFDictionary, CFRetained, CFString, CFType,
    };
    use objc2_security::{
        SecItemCopyMatching, errSecItemNotFound, errSecSuccess, kSecAttrAccount,
        kSecAttrModificationDate, kSecAttrService, kSecClass, kSecClassGenericPassword,
        kSecMatchLimit, kSecMatchLimitAll, kSecReturnAttributes,
    };

    use super::*;

    const TOOL: &str = "/usr/bin/security";

    impl KeyStore for Keychain {
        fn read(&self) -> Result<Option<Keys>> {
            let Some(account) = self.newest_account()? else {
                return Ok(None);
            };
            let found = Command::new(TOOL)
                .args(["find-generic-password", "-s", &self.service, "-a", &account])
                .arg("-w")
                .output()
                .context("the Keychain could not be opened")?;
            ensure!(
                found.status.success(),
                "The Keychain did not give out the keys for quran.com."
            );
            Ok(Keys::new(&account, &String::from_utf8_lossy(&found.stdout)))
        }

        fn write(&self, keys: &Keys) -> Result<()> {
            let mut tool = Command::new(TOOL)
                .arg("-i")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .context("the Keychain could not be opened")?;
            let line = format!(
                "add-generic-password -U -s {} -a {} -w {}\n",
                self.service, keys.client_id, keys.secret
            );
            tool.stdin
                .take()
                .context("the Keychain could not be opened")?
                .write_all(line.as_bytes())?;
            tool.wait()?;
            ensure!(
                self.read()?.as_ref() == Some(keys),
                "The Keychain did not keep the keys."
            );
            Ok(())
        }
    }

    impl Keychain {
        fn newest_account(&self) -> Result<Option<String>> {
            let service = CFString::from_str(&self.service);
            let mut found: *const CFType = std::ptr::null();
            let (status, account_key, date_key) = unsafe {
                let query = CFDictionary::<CFString, CFType>::from_slices(
                    &[
                        kSecClass,
                        kSecAttrService,
                        kSecMatchLimit,
                        kSecReturnAttributes,
                    ],
                    &[
                        kSecClassGenericPassword.as_ref(),
                        service.as_ref(),
                        kSecMatchLimitAll.as_ref(),
                        CFBoolean::new(true).as_ref(),
                    ],
                );
                (
                    SecItemCopyMatching(query.as_opaque(), &mut found),
                    kSecAttrAccount,
                    kSecAttrModificationDate,
                )
            };
            if status == errSecItemNotFound {
                return Ok(None);
            }
            ensure!(status == errSecSuccess, "The Keychain could not be read.");
            let found =
                std::ptr::NonNull::new(found.cast_mut()).context("the Keychain gave no answer")?;
            let entries = unsafe { CFRetained::from_raw(found) }
                .downcast::<CFArray>()
                .ok()
                .context("the Keychain gave no list")?;
            let entries = unsafe { entries.cast_unchecked::<CFDictionary<CFString, CFType>>() };
            let accounts = entries.iter().filter_map(|entry| {
                let account = entry.get(account_key)?.downcast::<CFString>().ok()?;
                let changed = entry
                    .get(date_key)
                    .and_then(|date| date.downcast::<CFDate>().ok())
                    .map_or(f64::MIN, |date| date.absolute_time());
                Some((changed, account.to_string()))
            });
            Ok(accounts
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, account)| account))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        #[ignore = "writes to this Mac's Keychain, and takes it out again"]
        fn live_the_newest_keys_are_the_ones_in_use() {
            let service = format!("polar-code-test-{}", std::process::id());
            let keychain = Keychain {
                service: service.clone(),
            };
            assert_eq!(keychain.read().unwrap(), None);
            let first = Keys::new("first-id", "s3cret-one").unwrap();
            let second = Keys::new("second-id", "s3cret/two+=").unwrap();
            for keys in [&first, &second, &first] {
                keychain.write(keys).unwrap();
                assert!(keychain.read().unwrap().as_ref() == Some(keys));
                std::thread::sleep(std::time::Duration::from_millis(1100));
            }
            for account in ["first-id", "second-id"] {
                let removed = Command::new(TOOL)
                    .args(["delete-generic-password", "-s", &service, "-a", account])
                    .output()
                    .unwrap();
                assert!(removed.status.success());
            }
            assert_eq!(keychain.read().unwrap(), None);
        }
    }
}

#[cfg(not(target_os = "macos"))]
impl KeyStore for Keychain {
    fn read(&self) -> Result<Option<Keys>> {
        Ok(None)
    }

    fn write(&self, _: &Keys) -> Result<()> {
        anyhow::bail!("Keys for {} can only be kept on macOS.", self.service)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_trimmed_checked_and_never_printed() {
        let keys = Keys::new(" 0f-id \n", "s3cret\n").unwrap();
        assert_eq!((keys.client_id(), keys.secret()), ("0f-id", "s3cret"));
        assert_eq!(format!("{keys:?}"), "Keys(hidden)");
        for bad in [
            "",
            "  ",
            "two words",
            "a\nadd-generic-password",
            "-w",
            "\"q\"",
        ] {
            assert!(Keys::new(bad, "secret").is_none(), "{bad}");
            assert!(Keys::new("id", bad).is_none(), "{bad}");
        }
    }
}

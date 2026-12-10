use super::*;
use data_encoding::BASE32_NOPAD;
use ring::hmac;

pub(super) struct Totp {
    key: hmac::Key,
    id: [u8; 32],
}

impl Totp {
    pub(super) fn load(path: &Path) -> Result<Self> {
        let secret = std::fs::read_to_string(path).context("read administrator TOTP key")?;
        let decoded = BASE32_NOPAD
            .decode(
                secret
                    .trim()
                    .trim_end_matches('=')
                    .to_ascii_uppercase()
                    .as_bytes(),
            )
            .context("administrator TOTP key must be Base32")?;
        ensure!(
            (20..=64).contains(&decoded.len()),
            "administrator TOTP key must be 20–64 bytes"
        );
        Ok(Self {
            key: hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &decoded),
            id: Sha256::digest(decoded).into(),
        })
    }

    pub(super) fn confirm(&self, db: &Connection, code: Option<&str>, now: u32) -> Result<bool> {
        let Some(code) =
            code.filter(|code| code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()))
        else {
            return Ok(false);
        };
        let current = u64::from(now) / 30;
        let matched = (current.saturating_sub(1)..=current + 1)
            .filter(|step| bool::from(self.code(*step).as_bytes().ct_eq(code.as_bytes())))
            .last();
        let Some(step) = matched else {
            return Ok(false);
        };
        Ok(db.execute(
            "INSERT INTO totp_steps (key_id,last_step) VALUES (?,?) ON CONFLICT(key_id) DO UPDATE
             SET last_step=excluded.last_step WHERE totp_steps.last_step<excluded.last_step",
            params![self.id.as_slice(), step as i64],
        )? == 1)
    }

    fn code(&self, step: u64) -> String {
        let digest = hmac::sign(&self.key, &step.to_be_bytes());
        let digest = digest.as_ref();
        let offset = usize::from(digest[19] & 0x0f);
        let truncated =
            u32::from_be_bytes(digest[offset..offset + 4].try_into().expect("SHA-1 length"));
        format!("{:06}", (truncated & 0x7fff_ffff) % 1_000_000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6238_sha1_and_persistent_replay_protection() {
        let dir = tempfile::tempdir().unwrap();
        let key_file = dir.path().join("totp");
        std::fs::write(&key_file, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ\n").unwrap();
        let totp = Totp::load(&key_file).unwrap();
        let db_path = dir.path().join("admin.sqlite");
        let admin = Admin::open(&db_path, [0; 32]).unwrap();
        assert_eq!(totp.code(1), "287082");
        assert!(!totp.confirm(&admin.db(), None, 59).unwrap());
        assert!(!totp.confirm(&admin.db(), Some("123456"), 59).unwrap());
        assert!(totp.confirm(&admin.db(), Some("287082"), 59).unwrap());
        drop(admin);
        let admin = Admin::open(&db_path, [0; 32]).unwrap();
        assert!(!totp.confirm(&admin.db(), Some("287082"), 60).unwrap());
        assert!(totp.confirm(&admin.db(), Some(&totp.code(2)), 60).unwrap());
    }
}

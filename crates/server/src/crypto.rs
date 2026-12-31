use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{anyhow, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use rand::{rngs::OsRng, RngCore};
use sha2::{Digest, Sha256};
use std::path::Path;

/// Encrypts provider keys and webhook secrets at rest.
#[derive(Clone)]
pub struct Vault(Aes256Gcm);

impl Vault {
    /// Uses CUTLINE_SECRET_KEY (64 hex digits) or a key file created on first start.
    pub fn open(data: &Path) -> Result<Self> {
        let key = match std::env::var("CUTLINE_SECRET_KEY") {
            Ok(v) if !v.is_empty() => {
                hex::decode(v.trim()).context("CUTLINE_SECRET_KEY moet hexadecimaal zijn")?
            }
            _ => {
                let path = data.join("secret.key");
                if !path.exists() {
                    let mut k = [0u8; 32];
                    OsRng.fill_bytes(&mut k);
                    write_private(&path, hex::encode(k).as_bytes())?;
                }
                hex::decode(std::fs::read_to_string(&path)?.trim()).context("secret.key is beschadigd")?
            }
        };
        anyhow::ensure!(key.len() == 32, "de geheime sleutel moet 32 bytes lang zijn");
        Ok(Self(Aes256Gcm::new_from_slice(&key).map_err(|e| anyhow!("{e}"))?))
    }

    pub fn seal(&self, plain: &str) -> Result<String> {
        let mut nonce = [0u8; 12];
        OsRng.fill_bytes(&mut nonce);
        let mut out = nonce.to_vec();
        out.extend(
            self.0
                .encrypt(Nonce::from_slice(&nonce), plain.as_bytes())
                .map_err(|_| anyhow!("versleutelen is mislukt"))?,
        );
        Ok(STANDARD.encode(out))
    }

    pub fn open_secret(&self, sealed: &str) -> Result<String> {
        let raw = STANDARD.decode(sealed)?;
        anyhow::ensure!(raw.len() > 12, "beschadigd geheim");
        let plain = self
            .0
            .decrypt(Nonce::from_slice(&raw[..12]), &raw[12..])
            .map_err(|_| anyhow!("een opgeslagen API-key is niet meer leesbaar; vul hem opnieuw in"))?;
        Ok(String::from_utf8(plain)?)
    }
}

fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)?.write_all(data)?;
    Ok(())
}

pub fn random_token(prefix: &str) -> String {
    let mut b = [0u8; 32];
    OsRng.fill_bytes(&mut b);
    format!("{prefix}{}", hex::encode(b))
}

/// Tokens have 256 bits of entropy, so a plain hash is enough.
pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

pub fn hash_password(password: &str) -> Result<String> {
    use argon2::password_hash::{PasswordHasher, SaltString};
    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    let salt = SaltString::encode_b64(&salt).map_err(|e| anyhow!("{e}"))?;
    Ok(argon2::Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow!("{e}"))?
        .to_string())
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    use argon2::password_hash::{PasswordHash, PasswordVerifier};
    PasswordHash::new(hash)
        .is_ok_and(|h| argon2::Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

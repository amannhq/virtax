use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, KeyPair, KeyUsagePurpose,
};

#[derive(Debug, Clone)]
pub struct ClusterState {
    dir: PathBuf,
    pub kek: String,
    pub node_key: String,
    pub ca_cert_pem: Option<String>,
    pub ca_key_pem: Option<String>,
    pub api_key: Option<String>,
}

impl ClusterState {
    pub fn load_or_init(dir: &Path, need_default_ca: bool) -> Result<Self> {
        fs::create_dir_all(dir)
            .with_context(|| format!("failed to create state directory {}", dir.display()))?;
        restrict_dir_permissions(dir)?;

        let kek = read_or_create_secret(&dir.join("kek"), random_hex_32)?;
        let node_key = read_or_create_secret(&dir.join("node-key"), random_hex_32)?;

        let (ca_cert_pem, ca_key_pem) = if need_default_ca {
            let cert_path = dir.join("ca.pem");
            let key_path = dir.join("ca-key.pem");
            if cert_path.exists() && key_path.exists() {
                let cert = fs::read_to_string(&cert_path)
                    .with_context(|| format!("failed to read {}", cert_path.display()))?;
                let key = fs::read_to_string(&key_path)
                    .with_context(|| format!("failed to read {}", key_path.display()))?;
                (Some(cert), Some(key))
            } else {
                let (cert, key) = generate_default_ca()?;
                write_secret_file(&cert_path, &cert)?;
                write_secret_file(&key_path, &key)?;
                (Some(cert), Some(key))
            }
        } else {
            (None, None)
        };

        let api_key_path = dir.join("api-key");
        let api_key = if api_key_path.exists() {
            let text = fs::read_to_string(&api_key_path)
                .with_context(|| format!("failed to read {}", api_key_path.display()))?;
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        } else {
            None
        };

        Ok(Self {
            dir: dir.to_path_buf(),
            kek,
            node_key,
            ca_cert_pem,
            ca_key_pem,
            api_key,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn api_key_path(&self) -> PathBuf {
        self.dir.join("api-key")
    }

    pub fn save_api_key(&mut self, key: &str) -> Result<()> {
        let trimmed = key.trim();
        write_secret_file(&self.api_key_path(), &format!("{trimmed}\n"))?;
        self.api_key = Some(trimmed.to_owned());
        Ok(())
    }
}

fn read_or_create_secret(path: &Path, make: fn() -> Result<String>) -> Result<String> {
    if path.exists() {
        let existing = fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        let trimmed = existing.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_owned());
        }
    }
    let secret = make()?;
    write_secret_file(path, &format!("{secret}\n"))?;
    Ok(secret)
}

fn random_hex_32() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| anyhow::anyhow!("randomness failed: {error}"))?;
    let mut out = String::with_capacity(64);
    for byte in bytes {
        let _ = write!(&mut out, "{byte:02x}");
    }
    Ok(out)
}

fn generate_default_ca() -> Result<(String, String)> {
    let mut params = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "Virtax Cluster CA");
    params.distinguished_name = dn;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];

    let key_pair = KeyPair::generate().context("failed to generate CA key pair")?;
    let cert = params
        .self_signed(&key_pair)
        .context("failed to self-sign default cluster CA")?;
    Ok((cert.pem(), key_pair.serialize_pem()))
}

fn write_secret_file(path: &Path, contents: &str) -> Result<()> {
    fs::write(path, contents).with_context(|| format!("failed to write {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .with_context(|| format!("failed to chmod 0600 {}", path.display()))?;
    }
    Ok(())
}

fn restrict_dir_permissions(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .with_context(|| format!("failed to chmod 0700 {}", path.display()))?;
    }
    Ok(())
}

//! Loopback demo helpers. Never use generated development identities as production credentials.
use std::{
    fs,
    io::{BufReader, Write},
    path::Path,
    sync::Arc,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        self,
        pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, pem::PemObject},
    },
};

pub fn create_test_identity(dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    fs::create_dir_all(dir)?;
    for name in ["localhost.pem", "localhost.key"] {
        if dir.join(name).exists() {
            return Err(format!("{} already exists", name).into());
        }
    }
    let cert = rcgen::generate_simple_self_signed(vec![String::from("localhost")])?;
    let mut private = fs::OpenOptions::new();
    private.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        private.mode(0o600);
    }
    private
        .open(dir.join("localhost.key"))?
        .write_all(cert.signing_key.serialize_pem().as_bytes())?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join("localhost.pem"))?
        .write_all(cert.cert.pem().as_bytes())?;
    Ok(())
}

pub fn acceptor(dir: &Path) -> Result<TlsAcceptor, Box<dyn std::error::Error>> {
    let cert = CertificateDer::from_pem_file(dir.join("localhost.pem"))?;
    let key = PrivatePkcs8KeyDer::from_pem_reader(BufReader::new(fs::File::open(
        dir.join("localhost.key"),
    )?))?;
    #[allow(deprecated)] // Use the standard algorithms implemented by the selected provider.
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![cert], PrivateKeyDer::Pkcs8(key))?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

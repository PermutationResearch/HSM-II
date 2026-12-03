from pathlib import Path
p=Path('/Users/cno/hyper-stigmergic-morphogenesisII/.codex/session-integration-legacy493-01a134ae/checkout')
f=p/'scripts/company-os-legacy-profile-rehearsal.mjs';s=f.read_text().replace('createHash, randomBytes, randomInt','createHash, generateKeyPairSync, randomBytes, randomInt')
s=s.replace("      const result = { ...env, APP_ENV:","""      const deviceKeys = Array.from({length:4},()=>{
        const {publicKey}=generateKeyPairSync('ed25519');
        const bytes=publicKey.export({type:'spki',format:'der'}).subarray(-32);
        return {public_key_base64:bytes.toString('base64'), thumbprint:createHash('sha256').update(bytes).digest('hex')};
      });
      const result = { ...env, HSM_LEGACY_REHEARSAL_DEVICE_KEYS:JSON.stringify(deviceKeys), APP_ENV:""")
f.write_text(s)
f=p/'crates/company-os-core/tests/legacy493_profile_rehearsal.rs';s=f.read_text();s=s.replace('use sha2::{Digest, Sha256};\n','')
s=s.replace('''async fn seed(pool: &PgPool, role: &str) -> Result<Fixture> {
''','''async fn seed(pool: &PgPool, role: &str) -> Result<Fixture> {
    // The owned Node fixture generates genuine distinct Ed25519 public keys;
    // no signing key is retained or passed into the SQL/bootstrap executable.
    static NEXT_KEY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let keys: serde_json::Value = serde_json::from_str(&std::env::var("HSM_LEGACY_REHEARSAL_DEVICE_KEYS")?)?;
    let key = keys.get(NEXT_KEY.fetch_add(1,std::sync::atomic::Ordering::Relaxed)).context("owned distinct fixture device key")?;
    let public_key = key["public_key_base64"].as_str().context("fixture public key")?;
    let thumbprint = key["thumbprint"].as_str().context("fixture key checksum")?;
''')
s=s.replace('''        .bind(identity).bind("ERERERERERERERERERERERERERERERERERERERERERE=" )
        .bind(format!("{:x}",Sha256::digest([17_u8;32])))''','''        .bind(identity).bind(public_key)
        .bind(thumbprint)''')
assert 'Sha256' not in s and 'ERERER' not in s
f.write_text(s)
f=Path('/Users/cno/hyper-stigmergic-morphogenesisII/tasks/session-integration-recovery-01a134ae/legacy-profile/core-compile-driver.py');s=f.read_text().replace("proof/core-build-attestation-acl'","proof/core-build-unique-device'").replace("proof/core-build-acl-attempt-anchor.json'","proof/core-build-device-attempt-anchor.json'");f.write_text(s)
